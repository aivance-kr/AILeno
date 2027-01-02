# 실시간 (SSE · WebSocket)

## SSE

```rust
// 컨트롤러: 구독 엔드포인트
pub async fn stream(ctx: Ctx) -> AppResult { ctx.sse(Some("notice_created")) }

// 어디서든 발행
ctx.broadcast("notice_created", "<div>새 공지</div>");
ctx.broadcast_json("notice_created", &payload);
```

## WebSocket

```rust
app.ws("/ws", |socket, state| async move {
    // socket 처리
})
```

`app.ws` 의 수신 한도는 메시지 64MB, 프레임 16MB 입니다. 외부에 공개하는 라우트는 한도를 낮춥니다.

```rust
use aileno::core::WsLimits;

app.ws_with_limits("/ws", WsLimits::new(64 * 1024), |mut socket, state| async move {
    while let Some(Ok(msg)) = socket.recv().await {
        // 한도 이내의 메시지만 온다
    }
})
```

- `WsLimits::new(n)` 은 메시지와 프레임에 같은 한도를 겁니다. 따로 정하려면 `WsLimits { max_message_size, max_frame_size }` 를 씁니다.
- 한도를 넘으면 메시지는 핸들러에 오지 않고 `socket.recv()` 가 `Some(Err(_))` 를 반환합니다. 이때 루프를 끝내야 연결이 끊깁니다.
- 클라이언트에는 별도 안내가 가지 않습니다. 안내가 필요하면 핸들러에서 더 작은 크기로 먼저 검사합니다.

### 로그인 사용자·IP 읽기

`app.ws_with_ctx` 의 핸들러는 `AppState` 대신 `Ctx` 를 받습니다. 수신 한도는 필수입니다.

```rust
app.ws_with_ctx("/ws/{room}", WsLimits::new(64 * 1024), |mut socket, ctx| async move {
    let Some(user_id) = ctx.session.get::<i64>("user_id").await else {
        return; // 로그인하지 않았으면 연결을 닫는다
    };
    tracing::info!(user_id, ip = %ctx.ip, "채팅 연결");
    while let Some(Ok(msg)) = socket.recv().await {
        // ctx.db, ctx.cache, ctx.state.realtime 도 쓸 수 있다
    }
})
```

- 다른 사이트에서 연 연결은 403 으로 거부합니다. `Origin` 의 호스트·포트가 `Host` 와 같아야 하며, 프록시를 쓰면 `Host` 를 원래 값으로 넘겨야 합니다(nginx: `proxy_set_header Host $http_host;`).
- 다른 출처의 프런트를 허용하려면 `CORS_ORIGINS` 에 적고 `CORS_CREDENTIALS=true` 로 둡니다. 다른 사이트라면 `SameSite` 때문에 세션 쿠키는 오지 않을 수 있습니다.
- `Origin` 이 없는 요청(브라우저가 아닌 클라이언트)은 통과합니다. `Origin` 검사는 인증이 아니므로 로그인 여부는 핸들러나 그룹 필터에서 확인합니다.
- 세션은 **연결 시점의 값**입니다. 이후 로그아웃하거나 정지돼도 연결은 끊기지 않으므로, 오래 유지되는 연결은 DB 에서 상태를 다시 확인합니다. 핸들러에서 바꾼 세션 값은 저장되지 않습니다.
- `app.ws`, `app.ws_with_limits` 는 `Origin` 을 검사하지 않습니다.

> SSE/WebSocket 브로드캐스트는 프로세스 내부 채널이라 **다중 인스턴스 간에 전파되지 않습니다.** 다중 인스턴스에서 쓰려면 별도 메시지 브로커가 필요합니다.
