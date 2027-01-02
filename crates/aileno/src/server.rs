//! 서버 수명 관리: 무중단 종료(graceful shutdown)와 핸들러 패닉 처리.

use crate::{core::AppError, realtime::RealtimeHub};
use axum::{
    body::Body,
    extract::{ConnectInfo, Request},
    response::{IntoResponse, Response},
    Router,
};
use hyper::{body::Incoming, server::conn::http1, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::{any::Any, future::Future, net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{oneshot, watch},
};
use tower_service::Service;

/// 대기 시간이 끝난 뒤, 중단한 작업이 큐·크론 락을 되돌려 놓을 때까지 더 기다리는 최대 시간
const RELEASE_WAIT: Duration = Duration::from_secs(2);

/// 핸들러·필터의 패닉을 일반 서버 오류(500)로 바꾼다. 상세 메시지는 개발 환경에서만 노출된다.
pub(crate) fn panic_response(payload: Box<dyn Any + Send + 'static>) -> Response {
    let detail = payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap_or("알 수 없는 패닉");
    AppError::msg(format!("요청 처리 중 패닉: {detail}")).into_response()
}

/// 종료 신호(Ctrl+C, 유닉스는 SIGTERM 포함)가 올 때까지 기다린다.
pub(crate) async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(e) = tokio::signal::ctrl_c().await {
            tracing::error!(error = %e, "Ctrl+C 신호 등록 실패");
            std::future::pending::<()>().await;
        }
    };

    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut stream) => {
                stream.recv().await;
            }
            Err(e) => {
                tracing::error!(error = %e, "SIGTERM 신호 등록 실패");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Running,
    /// 새 작업은 시작하지 않고 실행 중인 작업만 마무리한다
    Stopping,
    /// 실행 중인 작업도 중단한다
    Cancelled,
}

/// 큐 워커와 크론의 종료 단계·실행 수. 복제본은 같은 상태를 공유한다.
#[derive(Clone)]
pub(crate) struct Background {
    phase: Arc<watch::Sender<Phase>>,
    active: Arc<watch::Sender<usize>>,
}

/// 살아 있는 동안 실행 중으로 집계된다. 작업이 패닉해도 드롭되며 집계에서 빠진다.
pub(crate) struct ActiveGuard(Arc<watch::Sender<usize>>);

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n -= 1);
    }
}

impl Default for Background {
    fn default() -> Self {
        Self {
            phase: Arc::new(watch::Sender::new(Phase::Running)),
            active: Arc::new(watch::Sender::new(0)),
        }
    }
}

impl Background {
    /// 종료가 기다려야 할 태스크로 등록한다. 태스크를 띄우기 전에 호출한다.
    pub(crate) fn track(&self) -> ActiveGuard {
        self.active.send_modify(|n| *n += 1);
        ActiveGuard(self.active.clone())
    }

    pub(crate) fn is_stopping(&self) -> bool {
        *self.phase.borrow() != Phase::Running
    }

    /// 새 작업을 시작하지 말아야 할 때 끝난다.
    pub(crate) async fn stopping(&self) {
        let mut phase = self.phase.subscribe();
        let _ = phase.wait_for(|p| *p != Phase::Running).await;
    }

    /// 실행 중인 작업을 중단해야 할 때 끝난다.
    pub(crate) async fn cancelled(&self) {
        let mut phase = self.phase.subscribe();
        let _ = phase.wait_for(|p| *p == Phase::Cancelled).await;
    }

    fn stop(&self) {
        self.phase.send_replace(Phase::Stopping);
    }

    async fn idle(&self) {
        let mut active = self.active.subscribe();
        let _ = active.wait_for(|n| *n == 0).await;
    }

    /// 실행 중인 작업을 중단시키고 점유를 되돌려 놓을 때까지 잠시 기다린다.
    async fn cancel(&self) {
        self.phase.send_replace(Phase::Cancelled);
        if tokio::time::timeout(RELEASE_WAIT, self.idle())
            .await
            .is_err()
        {
            tracing::warn!("중단에 응답하지 않는 작업이 있습니다: 점유 만료 뒤 다시 실행됩니다");
        }
    }
}

/// `stop`이 끝날 때까지 연결을 받고, 이후 처리 중인 요청이 모두 끝나면 돌아온다.
///
/// `axum::serve`는 헤더 수신 시간을 제한할 수 없어 직접 연결을 처리한다. HTTP/1.1만 지원한다
/// (`axum::serve`도 `http2` feature 없이는 같다). HTTP/2는 앞단 프록시가 맡는다.
async fn serve(
    listener: TcpListener,
    app: Router,
    header_timeout: Option<Duration>,
    stop: impl Future<Output = ()>,
) {
    let mut http = http1::Builder::new();
    http.timer(TokioTimer::new())
        .header_read_timeout(header_timeout);
    // 연결마다 수신자를 하나씩 갖는다. 종료를 알리고, 모두 사라질 때까지 기다리는 데 쓴다
    let (stop_tx, stop_rx) = watch::channel(());
    tokio::pin!(stop);
    loop {
        let (stream, addr) = tokio::select! {
            _ = &mut stop => break,
            accepted = accept(&listener) => accepted,
        };
        let app = app.clone();
        let service = service_fn(move |req: Request<Incoming>| {
            let mut req = req.map(Body::new);
            // 클라이언트 소켓 주소(ConnectInfo)를 노출해 rate limit 이 IP 를 식별하게 한다
            req.extensions_mut().insert(ConnectInfo(addr));
            app.clone().call(req)
        });
        let connection = http
            .serve_connection(TokioIo::new(stream), service)
            .with_upgrades();
        let mut stopped = stop_rx.clone();
        tokio::spawn(async move {
            tokio::pin!(connection);
            let result = tokio::select! {
                result = connection.as_mut() => result,
                _ = stopped.changed() => {
                    // 쉬는 연결은 바로 닫고, 처리 중인 요청은 응답까지 마친다
                    connection.as_mut().graceful_shutdown();
                    connection.await
                }
            };
            // 클라이언트가 먼저 끊거나 헤더 수신 시간이 지난 연결이다. 서버 문제가 아니다
            if let Err(e) = result {
                tracing::debug!(error = %e, "연결 종료");
            }
        });
    }
    drop(listener);
    drop(stop_rx);
    let _ = stop_tx.send(());
    stop_tx.closed().await;
}

/// 다음 연결을 기다린다. 파일 디스크립터 부족 같은 오류로 서버를 끝내지 않고 잠시 뒤 다시 받는다.
async fn accept(listener: &TcpListener) -> (TcpStream, SocketAddr) {
    use std::io::ErrorKind;
    loop {
        match listener.accept().await {
            Ok(accepted) => return accepted,
            // 받기도 전에 클라이언트가 끊은 연결
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::ConnectionRefused
                        | ErrorKind::ConnectionAborted
                        | ErrorKind::ConnectionReset
                ) => {}
            Err(e) => {
                tracing::error!(error = %e, "연결 수락 실패");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

/// `signal`이 끝날 때까지 서비스하고, 이후 새 연결을 막은 채 처리 중인 요청을 최대 `grace` 동안 기다린다.
/// 큐 워커와 크론도 신호를 받으면 새 작업을 시작하지 않으며, 실행 중인 작업을 같은 `grace` 안에서 기다린다.
/// 시간 안에 못 끝난 작업은 중단하고 큐로 되돌린다.
/// SSE는 스스로 끝나지 않으므로 신호를 받는 즉시 닫는다(브라우저가 자동 재연결한다).
pub(crate) async fn serve_until<F>(
    listener: TcpListener,
    app: Router,
    realtime: RealtimeHub,
    background: Background,
    grace: Duration,
    header_timeout: Option<Duration>,
    signal: F,
) -> std::io::Result<()>
where
    F: Future<Output = ()> + Send + 'static,
{
    let (draining_tx, draining_rx) = oneshot::channel::<()>();
    let stopping = background.clone();
    let server = serve(listener, app, header_timeout, async move {
        signal.await;
        tracing::info!(
            grace_secs = grace.as_secs(),
            "종료 신호 수신: 처리 중인 요청과 작업을 마무리합니다"
        );
        stopping.stop();
        realtime.close();
        let _ = draining_tx.send(());
    });

    let finish = async {
        server.await;
        background.idle().await;
        Ok(())
    };

    let deadline = async {
        if draining_rx.await.is_err() {
            // 신호 없이 서버가 끝난 경우: 결과는 server 쪽이 돌려준다
            std::future::pending::<()>().await;
        }
        tokio::time::sleep(grace).await;
    };

    tokio::select! {
        result = finish => {
            if result.is_ok() {
                tracing::info!("서버 종료 완료");
            }
            result
        }
        _ = deadline => {
            tracing::warn!("종료 대기 시간 초과: 남은 요청과 작업을 끊고 종료합니다");
            background.cancel().await;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{extract::ws::WebSocketUpgrade, routing::get};
    use futures_util::{SinkExt, StreamExt};
    use std::time::Instant;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        sync::mpsc,
        task::JoinHandle,
        time::{sleep, timeout},
    };

    const WAIT: Duration = Duration::from_secs(5);

    struct Running {
        addr: SocketAddr,
        stop: oneshot::Sender<()>,
        /// 느린 핸들러가 시작되면 신호가 온다
        started: mpsc::UnboundedReceiver<()>,
        server: JoinHandle<std::io::Result<()>>,
    }

    /// `/slow`(지정한 시간 뒤 응답)와 `/sse`(끝나지 않는 스트림)를 가진 서버를 띄운다.
    async fn start(slow: Duration, grace: Duration) -> Running {
        start_with(slow, grace, None).await
    }

    async fn start_with(
        slow: Duration,
        grace: Duration,
        header_timeout: Option<Duration>,
    ) -> Running {
        let hub = RealtimeHub::new(8);
        let sse_hub = hub.clone();
        let (started_tx, started) = mpsc::unbounded_channel();
        let app = Router::new()
            .route(
                "/slow",
                get(move || async move {
                    let _ = started_tx.send(());
                    sleep(slow).await;
                    "finished"
                }),
            )
            .route("/sse", get(move || async move { sse_hub.sse_stream(None) }))
            .route(
                "/ip",
                get(|ConnectInfo(addr): ConnectInfo<SocketAddr>| async move { addr.to_string() }),
            )
            .route(
                "/ws",
                get(|ws: WebSocketUpgrade| async {
                    ws.on_upgrade(|mut socket| async move {
                        while let Some(Ok(msg)) = socket.recv().await {
                            if socket.send(msg).await.is_err() {
                                break;
                            }
                        }
                    })
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, stopped) = oneshot::channel::<()>();
        let server = tokio::spawn(serve_until(
            listener,
            app,
            hub,
            Background::default(),
            grace,
            header_timeout,
            async move {
                let _ = stopped.await;
            },
        ));
        Running {
            addr,
            stop,
            started,
            server,
        }
    }

    async fn request(addr: SocketAddr, path: &str) -> TcpStream {
        let mut socket = TcpStream::connect(addr).await.unwrap();
        socket
            .write_all(format!("GET {path} HTTP/1.1\r\nHost: test\r\n\r\n").as_bytes())
            .await
            .unwrap();
        socket
    }

    #[tokio::test]
    async fn in_flight_request_finishes_after_shutdown_signal() {
        let mut run = start(Duration::from_millis(300), WAIT).await;
        let mut socket = request(run.addr, "/slow").await;
        timeout(WAIT, run.started.recv()).await.unwrap().unwrap();

        run.stop.send(()).unwrap();

        let mut body = String::new();
        timeout(WAIT, socket.read_to_string(&mut body))
            .await
            .unwrap()
            .unwrap();
        assert!(body.starts_with("HTTP/1.1 200"), "{body}");
        assert!(body.contains("finished"), "{body}");
        timeout(WAIT, run.server).await.unwrap().unwrap().unwrap();
        assert!(
            TcpStream::connect(run.addr).await.is_err(),
            "종료 후에는 새 연결을 받지 않아야 한다"
        );
    }

    #[tokio::test]
    async fn open_sse_stream_does_not_delay_shutdown() {
        let run = start(Duration::ZERO, Duration::from_secs(60)).await;
        let mut socket = request(run.addr, "/sse").await;
        let mut head = [0u8; 12];
        timeout(WAIT, socket.read_exact(&mut head))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&head, b"HTTP/1.1 200");

        run.stop.send(()).unwrap();

        timeout(WAIT, run.server)
            .await
            .expect("SSE 연결 때문에 종료가 지연됨")
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn stuck_request_is_cut_off_after_grace_period() {
        let grace = Duration::from_millis(200);
        let mut run = start(Duration::from_secs(60), grace).await;
        let _socket = request(run.addr, "/slow").await;
        timeout(WAIT, run.started.recv()).await.unwrap().unwrap();

        let stopped_at = Instant::now();
        run.stop.send(()).unwrap();

        timeout(WAIT, run.server).await.unwrap().unwrap().unwrap();
        assert!(stopped_at.elapsed() >= grace);
    }

    const HEADER: Duration = Duration::from_millis(300);

    /// 서버가 연결을 닫을 때까지 걸린 시간과 받은 내용
    async fn until_closed(socket: &mut (impl AsyncReadExt + Unpin)) -> (Duration, String) {
        let started = Instant::now();
        let mut out = Vec::new();
        let _ = timeout(WAIT, socket.read_to_end(&mut out))
            .await
            .expect("서버가 연결을 닫지 않음");
        (
            started.elapsed(),
            String::from_utf8_lossy(&out).into_owned(),
        )
    }

    /// 헤더를 조금씩 계속 보내도 시간이 연장되지 않는다.
    #[tokio::test]
    async fn trickled_header_is_disconnected() {
        let run = start_with(Duration::ZERO, WAIT, Some(HEADER)).await;
        let (mut read, mut write) = TcpStream::connect(run.addr).await.unwrap().into_split();
        let writer = tokio::spawn(async move {
            let _ = write.write_all(b"GET /slow HTTP/1.1\r\nX-A: ").await;
            while write.write_all(b"a").await.is_ok() {
                sleep(Duration::from_millis(50)).await;
            }
        });
        let (elapsed, _) = until_closed(&mut read).await;
        writer.abort();
        assert!(elapsed < HEADER * 4, "{elapsed:?}");
    }

    #[tokio::test]
    async fn silent_connections_are_disconnected_before_and_between_requests() {
        let run = start_with(Duration::ZERO, WAIT, Some(HEADER)).await;
        let mut silent = TcpStream::connect(run.addr).await.unwrap();
        until_closed(&mut silent).await;

        let mut kept = request(run.addr, "/slow").await;
        let (_, body) = until_closed(&mut kept).await;
        assert!(body.contains("finished"), "{body}");
    }

    /// 제한은 헤더 수신에만 걸린다: 느린 응답·SSE·WebSocket 은 그보다 오래 간다.
    #[tokio::test]
    async fn header_limit_does_not_cut_slow_responses_or_streams() {
        let run = start_with(HEADER * 3, WAIT, Some(HEADER)).await;

        let slow = async {
            let mut socket = request(run.addr, "/slow").await;
            let (_, body) = until_closed(&mut socket).await;
            assert!(body.contains("finished"), "{body}");
        };
        let sse = async {
            let mut socket = request(run.addr, "/sse").await;
            let mut out = Vec::new();
            let read = socket.read_to_end(&mut out);
            assert!(timeout(HEADER * 3, read).await.is_err(), "SSE 가 끊겼다");
            assert!(out.starts_with(b"HTTP/1.1 200"));
        };
        let ws = async {
            let url = format!("ws://{}/ws", run.addr);
            let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
            sleep(HEADER * 3).await;
            ws.send("hi".into()).await.unwrap();
            let echoed = timeout(WAIT, ws.next()).await.unwrap().unwrap().unwrap();
            assert_eq!(echoed.to_text().unwrap(), "hi");
        };
        tokio::join!(slow, sse, ws);
    }

    #[tokio::test]
    async fn client_address_is_passed_to_handlers() {
        let run = start(Duration::ZERO, WAIT).await;
        let mut socket = request(run.addr, "/ip").await;
        let client = socket.local_addr().unwrap().to_string();
        let mut buf = vec![0u8; 1024];
        let n = timeout(WAIT, socket.read(&mut buf)).await.unwrap().unwrap();
        let res = String::from_utf8_lossy(&buf[..n]).into_owned();
        assert!(res.contains(&client), "{res}");
    }
}
