//! 요청 본문 수신·액션 실행 시간 제한. 요청 헤더 수신 제한은 연결 단위라 [`crate::server`]에 있다.
//!
//! - 본문(`BODY_TIMEOUT_SECS`): 전체 시간이 아니라 전송이 멈추거나 지나치게 느린 것을 끊는다.
//!   꾸준히 오는 대용량 업로드는 오래 걸려도 된다.
//! - 액션(`REQUEST_TIMEOUT_SECS`): 본문을 다 읽은 뒤 응답을 만들 때까지만 잰다. 그래서 업로드 시간,
//!   SSE·다운로드처럼 응답을 흘려보내는 시간, WebSocket 연결은 들어가지 않는다.

use crate::{
    config::{secs_or_off, AppConfig},
    core::{AppError, AppResult},
};
use axum::{
    body::{Body, HttpBody},
    extract::{Request, State},
    http::{header, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use futures_util::{stream, StreamExt};
use std::{
    future::Future,
    io,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::time::Instant;

/// 본문을 받을 때 지켜야 하는 평균 속도(바이트/초). 조각을 계속 보내며 시간을 끄는 연결을 거른다.
const MIN_BODY_RATE: u32 = 500;

/// `None`이면 제한하지 않는다.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Timeouts {
    pub body: Option<Duration>,
    pub action: Option<Duration>,
}

impl Timeouts {
    pub fn from_config(config: &AppConfig) -> Self {
        Self {
            body: secs_or_off(config.body_timeout_secs),
            action: secs_or_off(config.request_timeout_secs),
        }
    }
}

/// 이 요청의 본문 수신이 제한 시간에 걸렸는지
#[derive(Clone, Default)]
pub(crate) struct BodyTimedOut(Arc<AtomicBool>);

impl BodyTimedOut {
    pub fn get(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// 액션 실행 시간 제한을 `Ctx`에 전달한다.
#[derive(Clone, Copy)]
pub(crate) struct ActionLimit(pub Duration);

/// 본문에 수신 제한을 걸고, 걸린 요청은 핸들러가 무엇을 돌려줬든 408로 바꾼다.
pub(crate) async fn guard(
    State(timeouts): State<Timeouts>,
    mut req: Request,
    next: Next,
) -> Response {
    if let Some(limit) = timeouts.action {
        req.extensions_mut().insert(ActionLimit(limit));
    }
    let Some(limit) = timeouts.body.filter(|_| !req.body().is_end_stream()) else {
        return next.run(req).await;
    };
    let timed_out = BodyTimedOut::default();
    req.extensions_mut().insert(timed_out.clone());
    let req = req.map(|body| limit_body(body, limit, timed_out.clone()));
    let res = next.run(req).await;
    if timed_out.get() {
        tracing::warn!(
            limit_secs = limit.as_secs(),
            "요청 본문 수신 시간 초과 (BODY_TIMEOUT_SECS)"
        );
        return body_timeout_response();
    }
    res
}

pub(crate) fn body_timeout_response() -> Response {
    (
        StatusCode::REQUEST_TIMEOUT,
        [(header::CONNECTION, "close")],
        "요청 본문을 받는 시간이 초과되었습니다.",
    )
        .into_response()
}

/// 다음 조각이 `limit` 안에 오지 않거나, 처음 `limit` 이후 평균 속도가 [`MIN_BODY_RATE`]보다 느리면
/// 오류로 끝나는 본문. 시간은 본문을 읽기 시작한 때부터 잰다.
fn limit_body(body: Body, limit: Duration, timed_out: BodyTimedOut) -> Body {
    struct Reading {
        started: Instant,
        last: Instant,
        received: usize,
    }
    let state = (body.into_data_stream(), None::<Reading>, timed_out);
    Body::from_stream(stream::unfold(
        state,
        move |(mut data, reading, timed_out)| async move {
            let mut reading = reading.unwrap_or_else(|| {
                let now = Instant::now();
                Reading {
                    started: now,
                    last: now,
                    received: 0,
                }
            });
            if timed_out.get() {
                return None;
            }
            let earned = Duration::from_secs_f64(reading.received as f64 / MIN_BODY_RATE as f64);
            let deadline = (reading.last + limit).min(reading.started + limit + earned);
            let item = match tokio::time::timeout_at(deadline, data.next()).await {
                Ok(Some(Ok(bytes))) => {
                    reading.received += bytes.len();
                    reading.last = Instant::now();
                    Ok(bytes)
                }
                Ok(Some(Err(e))) => Err(e),
                Ok(None) => return None,
                Err(_) => {
                    timed_out.0.store(true, Ordering::Relaxed);
                    Err(axum::Error::new(io::Error::from(io::ErrorKind::TimedOut)))
                }
            };
            Some((item, (data, Some(reading), timed_out)))
        },
    ))
}

/// 액션을 제한 시간까지만 실행한다. 넘으면 액션을 다음 `.await`에서 중단하고 503으로 답한다.
pub(crate) async fn run_action<F>(action: F, limit: Option<Duration>) -> AppResult
where
    F: Future<Output = AppResult>,
{
    let Some(limit) = limit else {
        return action.await;
    };
    match tokio::time::timeout(limit, action).await {
        Ok(result) => result,
        Err(_) => {
            tracing::error!(
                limit_secs = limit.as_secs(),
                "요청 처리 시간 초과: 액션을 중단했습니다 (REQUEST_TIMEOUT_SECS)"
            );
            Err(AppError::Status(
                StatusCode::SERVICE_UNAVAILABLE,
                "처리 시간이 초과되었습니다. 잠시 후 다시 시도해 주세요.".to_string(),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        core::{App, Ctx},
        db::DbPool,
    };
    use std::{net::SocketAddr, time::Instant};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        time::{sleep, timeout},
    };
    use tower_sessions::MemoryStore;

    const LIMIT: Duration = Duration::from_millis(400);
    const WAIT: Duration = Duration::from_secs(5);

    /// `/upload`(본문 처리), `/slow`(LIMIT 의 두 배), `/sse` 를 가진 서버. 둘째 값은 `/upload` 액션이 실행됐는지.
    async fn start(timeouts: Timeouts) -> (SocketAddr, Arc<AtomicBool>) {
        let ran = Arc::new(AtomicBool::new(false));
        let flag = ran.clone();
        let db = DbPool::connect_lazy(&crate::dialect::dummy_url("unused")).unwrap();
        let app = App::with_pool(AppConfig::init(), db)
            .post("/upload", move |ctx: Ctx| {
                let flag = flag.clone();
                async move {
                    flag.store(true, Ordering::SeqCst);
                    let size = ctx.post("text").map_or(0, String::len);
                    Ok::<_, AppError>(format!("size={size}").into_response())
                }
            })
            .get("/slow", |_ctx: Ctx| async {
                sleep(LIMIT * 2).await;
                Ok::<_, AppError>("finished".into_response())
            })
            .get("/sse", sse)
            .into_router_with(MemoryStore::default(), timeouts);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let service = app.into_make_service_with_connect_info::<SocketAddr>();
            axum::serve(listener, service).await.unwrap();
        });
        (addr, ran)
    }

    async fn sse(ctx: Ctx) -> AppResult {
        ctx.sse(None)
    }

    async fn send(addr: SocketAddr, text: &str) -> TcpStream {
        let mut socket = TcpStream::connect(addr).await.unwrap();
        socket.write_all(text.as_bytes()).await.unwrap();
        socket
    }

    fn upload_head(content_type: &str, length: usize) -> String {
        format!(
            "POST /upload HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\
             Content-Type: {content_type}\r\nContent-Length: {length}\r\n\r\n"
        )
    }

    /// 연결이 닫힐 때까지 읽는다.
    async fn read_all(socket: &mut (impl AsyncReadExt + Unpin)) -> String {
        let mut out = Vec::new();
        // 본문을 다 받지 않고 닫으면 RST 가 올 수 있다. 받은 데까지만 본다.
        let _ = timeout(WAIT, socket.read_to_end(&mut out))
            .await
            .expect("서버가 연결을 닫지 않음");
        String::from_utf8_lossy(&out).into_owned()
    }

    fn body_limit() -> Timeouts {
        Timeouts {
            body: Some(LIMIT),
            action: None,
        }
    }

    #[tokio::test]
    async fn stalled_form_body_is_408_and_action_does_not_run() {
        let (addr, ran) = start(body_limit()).await;
        let head = upload_head("application/x-www-form-urlencoded", 100);
        let mut socket = send(addr, &format!("{head}text=abc")).await;
        let res = read_all(&mut socket).await;
        assert!(res.starts_with("HTTP/1.1 408"), "{res}");
        assert!(!ran.load(Ordering::SeqCst));
    }

    /// 멀티파트 해석은 중간에 끊긴 본문을 "끝"으로 본다. 반쪽 폼이 처리되면 안 된다.
    #[tokio::test]
    async fn stalled_multipart_body_is_408_and_action_does_not_run() {
        let (addr, ran) = start(body_limit()).await;
        for part in [
            "--X\r\nContent-Disposition: form-data; name=\"text\"\r\n\r\nabc\r\n--X\r\n",
            "--X\r\nContent-Disposition: form-data; name=\"text\"\r\n\r\nabc",
            "--X\r\nContent-Disposition: form-data; name=\"f\"; filename=\"a.txt\"\r\n\r\nabc",
        ] {
            let head = upload_head("multipart/form-data; boundary=X", 1000);
            let mut socket = send(addr, &format!("{head}{part}")).await;
            let res = read_all(&mut socket).await;
            assert!(res.starts_with("HTTP/1.1 408"), "{part}: {res}");
            assert!(!ran.load(Ordering::SeqCst), "{part}");
        }
    }

    /// 조각이 계속 오더라도 바이트 단위로 흘려보내는 연결은 끊는다.
    #[tokio::test]
    async fn trickled_body_is_408() {
        let (addr, ran) = start(body_limit()).await;
        let head = upload_head("application/x-www-form-urlencoded", 1000);
        let (mut read, mut write) = send(addr, &head).await.into_split();
        let writer = tokio::spawn(async move {
            while write.write_all(b"a").await.is_ok() {
                sleep(Duration::from_millis(50)).await;
            }
        });
        let started = Instant::now();
        let res = read_all(&mut read).await;
        writer.abort();
        assert!(res.starts_with("HTTP/1.1 408"), "{res}");
        assert!(started.elapsed() < LIMIT * 4, "{:?}", started.elapsed());
        assert!(!ran.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn steady_upload_may_take_longer_than_the_limit() {
        let (addr, ran) = start(body_limit()).await;
        let chunk = "a".repeat(2_000);
        let head = upload_head("application/x-www-form-urlencoded", 5 + chunk.len() * 16);
        let mut socket = send(addr, &format!("{head}text=")).await;
        let started = Instant::now();
        for _ in 0..16 {
            sleep(Duration::from_millis(60)).await;
            socket.write_all(chunk.as_bytes()).await.unwrap();
        }
        assert!(started.elapsed() > LIMIT * 2);
        let res = read_all(&mut socket).await;
        assert!(res.contains("size=32000"), "{res}");
        assert!(ran.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn slow_action_is_503_only_when_limited() {
        let limited = Timeouts {
            body: None,
            action: Some(LIMIT),
        };
        let request = "GET /slow HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n";
        let (addr, _) = start(limited).await;
        let res = read_all(&mut send(addr, request).await).await;
        assert!(res.starts_with("HTTP/1.1 503"), "{res}");
        assert!(!res.contains("finished"), "{res}");

        let (addr, _) = start(Timeouts::default()).await;
        let res = read_all(&mut send(addr, request).await).await;
        assert!(res.contains("finished"), "{res}");
    }

    #[tokio::test]
    async fn sse_stream_outlives_the_action_limit() {
        let (addr, _) = start(Timeouts {
            body: Some(LIMIT),
            action: Some(LIMIT),
        })
        .await;
        let mut socket = send(addr, "GET /sse HTTP/1.1\r\nHost: test\r\n\r\n").await;
        let mut head = [0u8; 12];
        timeout(WAIT, socket.read_exact(&mut head))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&head, b"HTTP/1.1 200");
        let mut buf = [0u8; 1024];
        let closed = async { while socket.read(&mut buf).await.unwrap() > 0 {} };
        assert!(
            timeout(LIMIT * 3, closed).await.is_err(),
            "SSE 연결이 끊겼다"
        );
    }

    #[test]
    fn zero_seconds_turns_a_limit_off() {
        let mut config = AppConfig::from_env();
        config.body_timeout_secs = 0;
        config.request_timeout_secs = 7;
        let timeouts = Timeouts::from_config(&config);
        assert_eq!(timeouts.body, None);
        assert_eq!(timeouts.action, Some(Duration::from_secs(7)));
    }
}
