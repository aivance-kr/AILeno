use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::stream::Stream;
use serde::Serialize;
use std::{convert::Infallible, time::Duration};
use tokio::sync::{broadcast, watch};
use tokio_stream::{wrappers::BroadcastStream, StreamExt};

/// 실시간으로 전달되는 이벤트
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct RealtimeMessage {
    pub event: String,
    pub data: String,
}

/// 전역 실시간 허브 (SSE / WebSocket 공용 broadcast 채널)
#[derive(Clone)]
pub struct RealtimeHub {
    sender: broadcast::Sender<RealtimeMessage>,
    /// 서버 종료 여부. true가 되면 열린 SSE 스트림이 모두 끝난다
    closed: watch::Sender<bool>,
}

impl RealtimeHub {
    pub fn new(capacity: usize) -> Self {
        let (sender, _) = broadcast::channel(capacity);
        let (closed, _) = watch::channel(false);
        Self { sender, closed }
    }

    /// 열린 SSE 스트림을 모두 끝낸다. 서버 종료 시 호출한다(끝나지 않는 연결이 종료를 막지 않도록).
    pub(crate) fn close(&self) {
        self.closed.send_replace(true);
    }

    /// 텍스트/HTML 조각 발행 (수신자 0명이어도 무시)
    pub fn publish_raw(&self, event: &str, data: impl Into<String>) {
        let _ = self.sender.send(RealtimeMessage {
            event: event.to_string(),
            data: data.into(),
        });
    }

    pub fn publish_json<S: Serialize>(&self, event: &str, payload: &S) {
        if let Ok(json) = serde_json::to_string(payload) {
            self.publish_raw(event, json);
        }
    }

    /// SSE 스트림. `filter_event`가 있으면 해당 이벤트만 전달한다.
    pub(crate) fn sse_stream(
        &self,
        filter_event: Option<String>,
    ) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
        let stream = BroadcastStream::new(self.sender.subscribe()).filter_map(move |res| {
            let msg = res.ok()?; // Lagged 수신자는 건너뜀
            if filter_event.as_deref().is_some_and(|t| t != msg.event) {
                return None;
            }
            Some(Ok(Event::default().event(msg.event).data(msg.data)))
        });
        let mut closed = self.closed.subscribe();
        let stream = futures_util::StreamExt::take_until(stream, async move {
            let _ = closed.wait_for(|closed| *closed).await;
        });
        Sse::new(stream).keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("ping"),
        )
    }

    pub fn subscribe(&self) -> broadcast::Receiver<RealtimeMessage> {
        self.sender.subscribe()
    }

    /// 현재 구독 중인 수신자 수 (연결 정리 검증용)
    #[cfg(test)]
    pub fn receiver_count(&self) -> usize {
        self.sender.receiver_count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use crate::core::{App, AppResult, Ctx, WsLimits};
    use axum::{
        body::{Body, BodyDataStream},
        extract::ws::Message,
        http::{header, Request, StatusCode},
        response::IntoResponse,
        Router,
    };
    use futures_util::{SinkExt as FuturesSinkExt, StreamExt as FuturesStreamExt};
    use sqlx::pool::PoolOptions;
    use tokio::time::{sleep, timeout};
    use tokio_tungstenite::tungstenite::{
        protocol::frame::{
            coding::{Data, OpCode},
            Frame,
        },
        Message as ClientMessage,
    };
    use tower::ServiceExt;

    const WAIT: Duration = Duration::from_secs(3);

    async fn push(ctx: Ctx) -> AppResult {
        let event = ctx.get("event").cloned().unwrap_or_default();
        let data = ctx.get("data").cloned().unwrap_or_default();
        ctx.broadcast(&event, data);
        Ok(StatusCode::NO_CONTENT.into_response())
    }

    async fn sse_all(ctx: Ctx) -> AppResult {
        ctx.sse(None)
    }

    async fn sse_chat(ctx: Ctx) -> AppResult {
        ctx.sse(Some("chat"))
    }

    async fn boom(ctx: Ctx) -> AppResult {
        if ctx.path == "/boom" {
            panic!("테스트 패닉");
        }
        ctx.redirect("/")
    }

    async fn count(ctx: Ctx) -> AppResult {
        Ok(ctx
            .state
            .realtime
            .receiver_count()
            .to_string()
            .into_response())
    }

    // DB를 쓰지 않으므로 연결하지 않는 lazy 풀로 충분하다
    fn test_router() -> Router {
        let pool = PoolOptions::<crate::db::Db>::new()
            .connect_lazy(
                &crate::dialect::dummy_url("none").replace("localhost", "u:p@127.0.0.1:1"),
            )
            .unwrap();
        App::with_pool(AppConfig::get(), pool)
            .get("/boom", boom)
            .get("/push", push)
            .get("/sse", sse_all)
            .get("/sse/chat", sse_chat)
            .get("/count", count)
            .ws("/ws", |mut socket, state| async move {
                let mut rx = state.realtime.subscribe();
                loop {
                    tokio::select! {
                        msg = rx.recv() => match msg {
                            Ok(m) => {
                                let text = format!("{}:{}", m.event, m.data);
                                if socket.send(Message::Text(text.into())).await.is_err() {
                                    break;
                                }
                            }
                            Err(_) => break,
                        },
                        incoming = socket.recv() => {
                            // 클라이언트 종료/오류 시 핸들러를 끝낸다
                            if !matches!(incoming, Some(Ok(_))) {
                                break;
                            }
                        }
                    }
                }
            })
            .into_router()
    }

    async fn send(router: &Router, uri: &str) -> axum::response::Response {
        router
            .clone()
            .oneshot(Request::get(uri).body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    async fn receiver_count(router: &Router) -> usize {
        let res = send(router, "/count").await;
        let bytes = axum::body::to_bytes(res.into_body(), 64).await.unwrap();
        String::from_utf8_lossy(&bytes).parse().unwrap()
    }

    /// SSE 본문에서 다음 청크를 읽는다 (스트림이 끝나지 않으므로 타임아웃 필수)
    async fn next_chunk(body: &mut BodyDataStream) -> String {
        let chunk = timeout(WAIT, FuturesStreamExt::next(body))
            .await
            .expect("SSE 청크 수신 타임아웃")
            .expect("SSE 스트림이 종료됨")
            .expect("SSE 본문 오류");
        String::from_utf8_lossy(&chunk).into_owned()
    }

    /// `cond`가 참이 될 때까지 폴링한다 (비동기 정리 대기)
    async fn eventually<F, Fut>(mut cond: F) -> bool
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        for _ in 0..60 {
            if cond().await {
                return true;
            }
            sleep(Duration::from_millis(50)).await;
        }
        false
    }

    #[tokio::test]
    async fn handler_panic_becomes_500_with_outer_headers() {
        let router = test_router();
        let res = send(&router, "/boom").await;
        assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
        // 요청 로그·보안 헤더 레이어가 패닉 응답에도 적용된다
        assert!(res.headers().contains_key("x-request-id"));
        assert!(res.headers().contains_key("x-content-type-options"));
        // 다음 요청은 정상 처리된다
        assert_eq!(send(&router, "/count").await.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn broadcast_reaches_sse_client() {
        let router = test_router();
        let res = send(&router, "/sse").await;
        assert_eq!(res.status(), StatusCode::OK);
        assert!(res.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/event-stream"));
        let mut body = res.into_body().into_data_stream();

        let pushed = send(&router, "/push?event=notice&data=hello").await;
        assert_eq!(pushed.status(), StatusCode::NO_CONTENT);

        assert_eq!(
            next_chunk(&mut body).await,
            "event: notice\ndata: hello\n\n"
        );
    }

    #[tokio::test]
    async fn broadcast_reaches_every_sse_client() {
        let router = test_router();
        let mut a = send(&router, "/sse").await.into_body().into_data_stream();
        let mut b = send(&router, "/sse").await.into_body().into_data_stream();

        send(&router, "/push?event=notice&data=all").await;

        let expected = "event: notice\ndata: all\n\n";
        assert_eq!(next_chunk(&mut a).await, expected);
        assert_eq!(next_chunk(&mut b).await, expected);
    }

    #[tokio::test]
    async fn sse_filter_skips_other_events() {
        let router = test_router();
        let mut body = send(&router, "/sse/chat")
            .await
            .into_body()
            .into_data_stream();

        send(&router, "/push?event=notice&data=skip").await;
        send(&router, "/push?event=chat&data=keep").await;

        assert_eq!(next_chunk(&mut body).await, "event: chat\ndata: keep\n\n");
    }

    #[tokio::test]
    async fn broadcast_without_receivers_is_noop() {
        let router = test_router();
        let res = send(&router, "/push?event=notice&data=nobody").await;
        assert_eq!(res.status(), StatusCode::NO_CONTENT);
    }

    #[tokio::test]
    async fn sse_disconnect_releases_receiver() {
        let router = test_router();
        assert_eq!(receiver_count(&router).await, 0);

        let res = send(&router, "/sse").await;
        assert_eq!(receiver_count(&router).await, 1);

        drop(res);
        assert!(
            eventually(|| async { receiver_count(&router).await == 0 }).await,
            "SSE 연결 종료 후 수신자가 정리되지 않음"
        );
    }

    /// 실제 TCP 서버를 띄운다 (WebSocket 업그레이드는 oneshot으로 검증할 수 없다)
    async fn spawn_server(router: Router) -> std::net::SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let service = router.into_make_service_with_connect_info::<std::net::SocketAddr>();
        tokio::spawn(async move {
            let _ = axum::serve(listener, service).await;
        });
        addr
    }

    #[tokio::test]
    async fn broadcast_reaches_websocket_client() {
        let router = test_router();
        let addr = spawn_server(router.clone()).await;
        let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
            .await
            .expect("WS 연결 실패");
        // 핸들러가 구독을 마칠 때까지 대기 (구독 전 발행은 유실된다)
        assert!(eventually(|| async { receiver_count(&router).await == 1 }).await);

        send(&router, "/push?event=notice&data=hi").await;

        let msg = timeout(WAIT, FuturesStreamExt::next(&mut ws))
            .await
            .expect("WS 메시지 수신 타임아웃")
            .expect("WS 스트림 종료")
            .expect("WS 오류");
        assert_eq!(msg, ClientMessage::Text("notice:hi".into()));
    }

    #[tokio::test]
    async fn websocket_close_releases_receiver() {
        let router = test_router();
        let addr = spawn_server(router.clone()).await;
        let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
            .await
            .expect("WS 연결 실패");
        assert!(eventually(|| async { receiver_count(&router).await == 1 }).await);

        ws.close(None).await.unwrap();
        drop(ws);

        assert!(
            eventually(|| async { receiver_count(&router).await == 0 }).await,
            "WS 연결 종료 후 수신자가 정리되지 않음"
        );
    }

    type WsClient = tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >;

    /// 핸들러가 받은 결과: 메시지 길이 또는 수신 오류
    type Received = tokio::sync::mpsc::UnboundedReceiver<Result<usize, String>>;

    /// 받은 메시지를 기록하는 WS 서버를 띄우고 연결한다. 한도가 없으면 기존 `App::ws` 를 쓴다.
    async fn connect_recorder(limits: Option<WsLimits>) -> (WsClient, Received) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let handler = move |mut socket: axum::extract::ws::WebSocket, _state| {
            let tx = tx.clone();
            async move {
                while let Some(incoming) = socket.recv().await {
                    match incoming {
                        Ok(msg) => {
                            let _ = tx.send(Ok(msg.into_data().len()));
                        }
                        Err(e) => {
                            let _ = tx.send(Err(e.to_string()));
                            break;
                        }
                    }
                }
            }
        };
        let pool = PoolOptions::<crate::db::Db>::new()
            .connect_lazy(
                &crate::dialect::dummy_url("none").replace("localhost", "u:p@127.0.0.1:1"),
            )
            .unwrap();
        let app = App::with_pool(AppConfig::get(), pool);
        let app = match limits {
            Some(l) => app.ws_with_limits("/ws", l, handler),
            None => app.ws("/ws", handler),
        };
        let addr = spawn_server(app.into_router()).await;
        let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
            .await
            .expect("WS 연결 실패");
        (ws, rx)
    }

    async fn next_received(rx: &mut Received) -> Result<usize, String> {
        timeout(WAIT, rx.recv())
            .await
            .expect("핸들러 수신 타임아웃")
            .expect("핸들러가 기록 없이 종료")
    }

    /// 핸들러가 메시지 대신 오류를 받고 연결이 끊겼는지 확인한다
    async fn assert_cut(ws: &mut WsClient, rx: &mut Received) {
        let got = next_received(rx).await;
        assert!(
            got.is_err(),
            "한도를 넘는 메시지가 핸들러에 전달됨: {got:?}"
        );
        let end = timeout(WAIT, FuturesStreamExt::next(ws))
            .await
            .expect("연결이 끊기지 않음");
        assert!(
            matches!(end, None | Some(Err(_)) | Some(Ok(ClientMessage::Close(_)))),
            "연결 종료 대신 메시지를 받음: {end:?}"
        );
    }

    fn fragment(len: usize, opcode: Data, fin: bool) -> ClientMessage {
        ClientMessage::Frame(Frame::message(vec![b'a'; len], OpCode::Data(opcode), fin))
    }

    #[tokio::test]
    async fn ws_limits_pass_message_at_limit_and_cut_over_limit() {
        let (mut ws, mut rx) = connect_recorder(Some(WsLimits::new(1024))).await;
        FuturesSinkExt::send(&mut ws, ClientMessage::Text("a".repeat(1024).into()))
            .await
            .unwrap();
        assert_eq!(next_received(&mut rx).await, Ok(1024));

        // 서버가 먼저 끊으면 전송이 실패할 수 있으므로 결과는 보지 않는다
        let _ = FuturesSinkExt::send(&mut ws, ClientMessage::Text("a".repeat(1025).into())).await;
        assert_cut(&mut ws, &mut rx).await;
    }

    #[tokio::test]
    async fn ws_limits_cut_fragmented_message_over_message_size() {
        // 프레임 각각은 한도 이내지만 합치면 메시지 한도를 넘는다
        let limits = WsLimits {
            max_message_size: 1024,
            max_frame_size: 800,
        };
        let (mut ws, mut rx) = connect_recorder(Some(limits)).await;
        let _ = FuturesSinkExt::send(&mut ws, fragment(700, Data::Text, false)).await;
        let _ = FuturesSinkExt::send(&mut ws, fragment(700, Data::Continue, true)).await;
        assert_cut(&mut ws, &mut rx).await;
    }

    #[tokio::test]
    async fn ws_limits_cut_single_frame_over_frame_size() {
        // 메시지 한도 이내라도 프레임 한도를 넘으면 끊는다
        let limits = WsLimits {
            max_message_size: 4096,
            max_frame_size: 1024,
        };
        let (mut ws, mut rx) = connect_recorder(Some(limits)).await;
        let _ = FuturesSinkExt::send(&mut ws, ClientMessage::Binary(vec![0; 2048].into())).await;
        assert_cut(&mut ws, &mut rx).await;
    }

    #[tokio::test]
    async fn ws_without_limits_keeps_default_size() {
        let (mut ws, mut rx) = connect_recorder(None).await;
        let len = 1024 * 1024;
        FuturesSinkExt::send(&mut ws, ClientMessage::Binary(vec![0; len].into()))
            .await
            .unwrap();
        assert_eq!(next_received(&mut rx).await, Ok(len));
    }

    async fn login(ctx: Ctx) -> AppResult {
        ctx.session.set("user_id", 7_i64).await?;
        ctx.session.set_flashdata("success", "저장됨").await?;
        Ok(StatusCode::NO_CONTENT.into_response())
    }

    /// POST 는 플래시를 자동으로 소비하지 않으므로 세션에 남아 있는지 그대로 볼 수 있다
    async fn take_flash(ctx: Ctx) -> AppResult {
        let flash: Option<String> = ctx.session.get_flashdata("success").await;
        Ok(flash.unwrap_or_default().into_response())
    }

    #[derive(Default)]
    struct DenyFilter;

    #[async_trait::async_trait]
    impl crate::core::Filter for DenyFilter {
        async fn before(
            &self,
            _req: &mut axum::extract::Request,
            _session: &crate::core::AppSession,
        ) -> Result<(), axum::response::Response> {
            Err(StatusCode::UNAUTHORIZED.into_response())
        }
    }

    /// 연결되면 `방|사용자|IP|x-test 헤더` 를 보내고, 이후 받은 메시지 길이를 돌려주는 라우터
    fn ctx_router() -> Router {
        use crate::core::Filter;
        async fn handler(mut socket: axum::extract::ws::WebSocket, ctx: Ctx) {
            let uid: Option<i64> = ctx.session.get("user_id").await;
            let hello = format!(
                "{}|{uid:?}|{}|{}",
                ctx.param("room").cloned().unwrap_or_default(),
                ctx.ip,
                ctx.header("x-test").unwrap_or("-"),
            );
            let _ = socket.send(Message::Text(hello.into())).await;
            while let Some(Ok(msg)) = socket.recv().await {
                let len = msg.into_data().len().to_string();
                if socket.send(Message::Text(len.into())).await.is_err() {
                    break;
                }
            }
        }
        let pool = PoolOptions::<crate::db::Db>::new()
            .connect_lazy(
                &crate::dialect::dummy_url("none").replace("localhost", "u:p@127.0.0.1:1"),
            )
            .unwrap();
        App::with_pool(AppConfig::get(), pool)
            .post("/login", login)
            .post("/flash", take_flash)
            .ws_with_ctx("/ws/{room}", WsLimits::new(1024), handler)
            .group("/deny", &[DenyFilter::boxed()], |g| {
                g.ws_with_ctx("/ws/{room}", WsLimits::new(1024), handler)
            })
            .into_router()
    }

    async fn post(router: &Router, uri: &str, cookie: &str) -> axum::response::Response {
        let req = Request::post(uri)
            .header(header::COOKIE, cookie)
            .body(Body::empty())
            .unwrap();
        router.clone().oneshot(req).await.unwrap()
    }

    async fn login_cookie(router: &Router) -> String {
        let res = post(router, "/login", "").await;
        let raw = res.headers()[header::SET_COOKIE].to_str().unwrap();
        raw.split(';').next().unwrap().to_string()
    }

    /// 헤더를 붙여 연결한다. 거부되면 HTTP 상태 코드를 돌려준다.
    async fn connect_with(
        addr: std::net::SocketAddr,
        path: &str,
        headers: &[(&'static str, &str)],
    ) -> Result<(WsClient, axum::http::HeaderMap), StatusCode> {
        use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Error};
        let mut req = format!("ws://{addr}{path}").into_client_request().unwrap();
        for (name, value) in headers {
            req.headers_mut().insert(*name, value.parse().unwrap());
        }
        match tokio_tungstenite::connect_async(req).await {
            Ok((ws, res)) => Ok((ws, res.headers().clone())),
            Err(Error::Http(res)) => Err(res.status()),
            Err(e) => panic!("WS 연결 오류: {e}"),
        }
    }

    async fn next_text(ws: &mut WsClient) -> String {
        timeout(WAIT, FuturesStreamExt::next(ws))
            .await
            .expect("WS 수신 타임아웃")
            .expect("WS 종료됨")
            .expect("WS 오류")
            .into_text()
            .unwrap()
            .to_string()
    }

    #[tokio::test]
    async fn ws_ctx_reads_session_user_ip_header_and_param() {
        let router = ctx_router();
        let cookie = login_cookie(&router).await;
        let addr = spawn_server(router).await;
        let (mut ws, _) = connect_with(addr, "/ws/lobby", &[("cookie", &cookie), ("x-test", "h")])
            .await
            .unwrap();
        assert_eq!(next_text(&mut ws).await, "lobby|Some(7)|127.0.0.1|h");
    }

    #[tokio::test]
    async fn ws_ctx_does_not_consume_flash() {
        let router = ctx_router();
        let cookie = login_cookie(&router).await;
        let addr = spawn_server(router.clone()).await;
        let (mut ws, _) = connect_with(addr, "/ws/a", &[("cookie", &cookie)])
            .await
            .unwrap();
        next_text(&mut ws).await;

        let res = post(&router, "/flash", &cookie).await;
        let body = axum::body::to_bytes(res.into_body(), 1024).await.unwrap();
        assert_eq!(body, "저장됨", "WS 연결이 다음 화면의 플래시를 지움");
    }

    #[tokio::test]
    async fn ws_ctx_anonymous_connection_creates_no_session() {
        let addr = spawn_server(ctx_router()).await;
        let (mut ws, headers) = connect_with(addr, "/ws/a", &[]).await.unwrap();
        assert_eq!(next_text(&mut ws).await, "a|None|127.0.0.1|-");
        assert!(!headers.contains_key(header::SET_COOKIE));
    }

    #[tokio::test]
    async fn ws_ctx_rejects_cross_site_origin() {
        let addr = spawn_server(ctx_router()).await;
        let same = format!("http://{addr}");
        assert!(connect_with(addr, "/ws/a", &[("origin", &same)])
            .await
            .is_ok());
        for origin in ["https://evil.example", "null"] {
            assert_eq!(
                connect_with(addr, "/ws/a", &[("origin", origin)])
                    .await
                    .err(),
                Some(StatusCode::FORBIDDEN),
                "{origin}"
            );
        }
    }

    #[tokio::test]
    async fn ws_ctx_runs_group_filters_before_upgrade() {
        let addr = spawn_server(ctx_router()).await;
        assert_eq!(
            connect_with(addr, "/deny/ws/a", &[]).await.err(),
            Some(StatusCode::UNAUTHORIZED)
        );
    }

    #[tokio::test]
    async fn ws_ctx_applies_limits() {
        let addr = spawn_server(ctx_router()).await;
        let (mut ws, _) = connect_with(addr, "/ws/a", &[]).await.unwrap();
        next_text(&mut ws).await;
        FuturesSinkExt::send(&mut ws, ClientMessage::Text("a".repeat(1024).into()))
            .await
            .unwrap();
        assert_eq!(next_text(&mut ws).await, "1024");

        let _ = FuturesSinkExt::send(&mut ws, ClientMessage::Text("a".repeat(1025).into())).await;
        let end = timeout(WAIT, FuturesStreamExt::next(&mut ws))
            .await
            .expect("연결이 끊기지 않음");
        assert!(
            matches!(end, None | Some(Err(_)) | Some(Ok(ClientMessage::Close(_)))),
            "한도를 넘는 메시지가 처리됨: {end:?}"
        );
    }
}
