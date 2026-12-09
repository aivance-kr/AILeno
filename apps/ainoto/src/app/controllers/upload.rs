//! 본문 이미지 업로드와 첨부파일 다운로드 (이슈 #77, TRD §6.4).

use super::board::valid_slug;
use crate::app::models::{board::Board, file::File, post::Post};
use crate::app::services::{
    policy::{self, Viewer},
    upload as up,
};
use crate::framework::core::{AppError, AppResult, Ctx};
use crate::framework::db::Model;
use axum::{
    http::{header, StatusCode},
    response::IntoResponse,
};

/// TinyMCE 가 읽는 JSON 오류 응답
fn json_error(status: StatusCode, msg: &str) -> AppResult {
    Ok((status, axum::Json(serde_json::json!({ "error": msg }))).into_response())
}

/// `POST /upload/image` — 로그인한 회원이 **글을 쓸 수 있는 게시판**(폼 필드 `board` = 슬러그)에서만.
/// 사용자별 분당 횟수·미연결 이미지 개수/용량 한도를 `store()` 전에 확인한다(#102).
/// 성공 시 `{"location": "<웹 경로>"}`. 글에 연결되기 전까지 `files.post_id` 는 NULL 이며 24시간 뒤 purge 대상이다.
pub async fn image(ctx: Ctx) -> AppResult {
    let viewer = policy::viewer(&ctx).await;
    let (Viewer::Member(uid) | Viewer::Admin(uid)) = viewer else {
        return json_error(StatusCode::UNAUTHORIZED, "로그인이 필요합니다.");
    };
    let slug = ctx.post("board").map(String::as_str).unwrap_or("");
    if !valid_slug(slug) {
        return json_error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "게시판을 지정해야 합니다.",
        );
    }
    let Some(board) = Board::query().where_eq("slug", slug).first(&ctx.db).await? else {
        return json_error(StatusCode::NOT_FOUND, "게시판을 찾을 수 없습니다.");
    };
    if !policy::can_write(&board, viewer) {
        return json_error(
            StatusCode::FORBIDDEN,
            "이 게시판에 글을 쓸 권한이 없습니다.",
        );
    }
    // 속도 제한: 사용자별 고정 윈도우. 캐시 오류는 fail-closed.
    match ctx.cache.incr(&format!("upload:img:{uid}"), 1, 60).await {
        Ok(n) if n <= up::upload_rate_per_min() => {}
        Ok(_) => {
            return json_error(
                StatusCode::TOO_MANY_REQUESTS,
                "업로드가 너무 잦습니다. 잠시 후 다시 시도하세요.",
            )
        }
        Err(e) => {
            tracing::error!(error = %e, "upload rate limit cache error");
            return json_error(StatusCode::SERVICE_UNAVAILABLE, "잠시 후 다시 시도하세요.");
        }
    }
    let Some(file) = ctx.file("file") else {
        return json_error(StatusCode::UNPROCESSABLE_ENTITY, "파일이 없습니다.");
    };
    if let Err(msg) = up::validate_image(file) {
        return json_error(StatusCode::UNPROCESSABLE_ENTITY, &msg);
    }
    // 쿼터: 글에 연결되지 않은 이미지 개수·총용량
    let (count, total) = up::orphan_usage(&ctx.db, uid).await?;
    if count >= up::orphan_max_count() || total + file.size() as i64 > up::orphan_max_total_bytes()
    {
        return json_error(
            StatusCode::TOO_MANY_REQUESTS,
            "글에 쓰지 않은 이미지가 너무 많습니다. 글을 등록하거나 잠시 뒤 다시 시도하세요.",
        );
    }
    let path = file.store(up::IMAGE_SUB_DIR).await?;
    let res = sqlx::query(
        "INSERT INTO files (user_id, kind, original_name, path, mime, size) \
         VALUES (?, 'image', ?, ?, ?, ?)",
    )
    .bind(uid)
    .bind(up::sanitize_filename(&file.filename))
    .bind(&path)
    .bind(&file.content_type)
    .bind(file.size() as i64)
    .execute(&ctx.db)
    .await;
    if let Err(e) = res {
        up::remove_disk(&path).await;
        return Err(e.into());
    }
    ctx.json(serde_json::json!({ "location": path }))
}

fn not_found() -> AppError {
    AppError::Status(StatusCode::NOT_FOUND, "파일을 찾을 수 없습니다.".into())
}

/// `GET /files/:id` — 글이 속한 게시판의 `can_read` 를 통과해야 내려준다. 항상 `attachment`.
/// 글에 연결되지 않은 파일은 올린 사람(과 운영자)만 받을 수 있다.
pub async fn download(ctx: Ctx) -> AppResult {
    let id: i64 = ctx
        .param("id")
        .and_then(|v| v.parse().ok())
        .filter(|id| *id > 0)
        .ok_or_else(not_found)?;
    let file = File::find(&ctx.db, id).await?.ok_or_else(not_found)?;
    let viewer = policy::viewer(&ctx).await;
    let current = format!("/files/{id}");
    match file.post_id {
        Some(pid) => {
            let post = Post::find(&ctx.db, pid).await?.ok_or_else(not_found)?;
            let board = Board::find(&ctx.db, post.board_id)
                .await?
                .ok_or_else(not_found)?;
            if !policy::can_read(&board, viewer) {
                return Err(policy::denied(viewer, &current));
            }
        }
        None => match viewer {
            Viewer::Admin(_) => {}
            Viewer::Member(uid) if uid == file.user_id => {}
            _ => return Err(policy::denied(viewer, &current)),
        },
    }
    let disk = up::disk_path(&file.path).ok_or_else(not_found)?;
    let bytes = tokio::fs::read(&disk).await.map_err(|_| not_found())?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (
                header::CONTENT_DISPOSITION,
                up::content_disposition(&file.original_name),
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (header::CACHE_CONTROL, "private, no-store".to_string()),
        ],
        bytes,
    )
        .into_response())
}
