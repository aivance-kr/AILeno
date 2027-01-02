//! DB 연결 풀 고갈 응답. 서버가 고장 난 것이 아니라 붐비는 것이므로 500이 아니라 503으로 답한다.
//!
//! 세션 저장소 오류는 세션을 읽는 쪽에서 "세션 없음"으로 바뀌어 사라진다. 그대로 두면 로그인한
//! 사용자가 로그인 화면으로 밀려나고, 세션을 만질 때마다 연결을 다시 기다린다. 그래서 요청마다
//! 표식을 두고, 세션 저장소가 한 번이라도 연결을 얻지 못하면 더 기다리지 않고 503으로 끝낸다.

use axum::{
    extract::Request,
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
};
use std::cell::Cell;

pub(crate) const MESSAGE: &str = "요청이 많아 처리하지 못했습니다. 잠시 후 다시 시도해 주세요.";

tokio::task_local! {
    static SESSION_UNAVAILABLE: Cell<bool>;
}

pub(crate) fn response() -> Response {
    (StatusCode::SERVICE_UNAVAILABLE, MESSAGE).into_response()
}

pub(crate) fn log() {
    tracing::error!(
        "DB 연결 풀 고갈: DB_ACQUIRE_TIMEOUT_SECS 안에 빈 연결을 얻지 못했습니다 (DB_MAX_CONNECTIONS, 느린 쿼리 확인)"
    );
}

/// 세션 저장소가 연결을 얻지 못했음을 이 요청에 남긴다. 요청 밖(정리 작업)에서는 로그만 남는다.
pub(crate) fn mark_session_unavailable() {
    log();
    let _ = SESSION_UNAVAILABLE.try_with(|flag| flag.set(true));
}

pub(crate) fn session_unavailable() -> bool {
    SESSION_UNAVAILABLE.try_with(Cell::get).unwrap_or(false)
}

/// 세션 레이어 바로 바깥에 건다.
pub(crate) async fn guard(req: Request, next: Next) -> Response {
    SESSION_UNAVAILABLE
        .scope(Cell::new(false), async {
            let res = next.run(req).await;
            if session_unavailable() {
                response()
            } else {
                res
            }
        })
        .await
}
