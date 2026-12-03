use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::stream::Stream;
use serde::Serialize;
use std::{convert::Infallible, time::Duration};
use tokio::sync::broadcast;
use tokio_stream::{wrappers::BroadcastStream, StreamExt};

/// 실시간으로 전달되는 이벤트
#[derive(Clone, Debug)]
pub struct RealtimeMessage {
    pub event: String,
    pub data: String,
}

/// 전역 실시간 허브 (SSE / WebSocket 공용 broadcast 채널)
#[derive(Clone)]
pub struct RealtimeHub {
    sender: broadcast::Sender<RealtimeMessage>,
}

impl RealtimeHub {
    pub fn new(capacity: usize) -> Self {
        let (sender, _) = broadcast::channel(capacity);
        Self { sender }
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
    pub fn sse_stream(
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
        Sse::new(stream).keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("ping"),
        )
    }

    pub fn subscribe(&self) -> broadcast::Receiver<RealtimeMessage> {
        self.sender.subscribe()
    }
}
