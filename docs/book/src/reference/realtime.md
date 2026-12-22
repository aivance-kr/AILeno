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

> SSE/WebSocket 브로드캐스트는 프로세스 내부 채널이라 **다중 인스턴스 간에 전파되지 않습니다.** 다중 인스턴스에서 쓰려면 별도 메시지 브로커가 필요합니다.
