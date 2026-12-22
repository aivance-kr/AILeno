//! 서버 수명 관리: 무중단 종료(graceful shutdown)와 핸들러 패닉 처리.

use crate::{core::AppError, realtime::RealtimeHub};
use axum::{
    response::{IntoResponse, Response},
    Router,
};
use std::{
    any::Any,
    future::{Future, IntoFuture},
    net::SocketAddr,
    time::Duration,
};
use tokio::{net::TcpListener, sync::oneshot};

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

/// `signal`이 끝날 때까지 서비스하고, 이후 새 연결을 막은 채 처리 중인 요청을 최대 `grace` 동안 기다린다.
/// SSE는 스스로 끝나지 않으므로 신호를 받는 즉시 닫는다(브라우저가 자동 재연결한다).
pub(crate) async fn serve_until<F>(
    listener: TcpListener,
    app: Router,
    realtime: RealtimeHub,
    grace: Duration,
    signal: F,
) -> std::io::Result<()>
where
    F: Future<Output = ()> + Send + 'static,
{
    let (draining_tx, draining_rx) = oneshot::channel::<()>();
    // 클라이언트 소켓 주소(ConnectInfo)를 노출해 rate limit 이 IP 를 식별하게 한다
    let service = app.into_make_service_with_connect_info::<SocketAddr>();
    let server = axum::serve(listener, service)
        .with_graceful_shutdown(async move {
            signal.await;
            tracing::info!(
                grace_secs = grace.as_secs(),
                "종료 신호 수신: 처리 중인 요청을 마무리합니다"
            );
            realtime.close();
            let _ = draining_tx.send(());
        })
        .into_future();

    let deadline = async {
        if draining_rx.await.is_err() {
            // 신호 없이 서버가 끝난 경우: 결과는 server 쪽이 돌려준다
            std::future::pending::<()>().await;
        }
        tokio::time::sleep(grace).await;
    };

    tokio::select! {
        result = server => {
            if result.is_ok() {
                tracing::info!("서버 종료 완료");
            }
            result
        }
        _ = deadline => {
            tracing::warn!("종료 대기 시간 초과: 남은 요청을 끊고 종료합니다");
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::get;
    use std::time::Instant;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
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
            .route("/sse", get(move || async move { sse_hub.sse_stream(None) }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, stopped) = oneshot::channel::<()>();
        let server = tokio::spawn(serve_until(listener, app, hub, grace, async move {
            let _ = stopped.await;
        }));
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
}
