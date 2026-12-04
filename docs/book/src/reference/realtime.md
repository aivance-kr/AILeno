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

> SSE/WebSocket 브로드캐스트는 프로세스 내부 채널이라 **다중 인스턴스 간에 전파되지 않습니다.** 다중 인스턴스에서 쓰려면 별도 메시지 브로커가 필요합니다.
