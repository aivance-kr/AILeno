use axum::{
    body::Body,
    extract::Path,
    http::{header, StatusCode},
    response::{IntoResponse, Response},
};
use minijinja::Environment;

/// MiniJinja 템플릿 로더. 개발=디스크(F5 즉시 반영) / 운영=바이너리 내장.
/// `bypass_overlay` 가 true 면 테마 오버레이를 무시한다(테마 렌더 실패 시 기본 테마 폴백용).
pub fn configure_jinja_loader(
    env: &mut Environment<'static>,
    view_dir: &str,
    bypass_overlay: bool,
) {
    let (base, rev) = if bypass_overlay {
        (String::new(), String::new())
    } else {
        (crate::theme::asset_base(), crate::theme::asset_rev())
    };
    env.add_function("theme_asset", move |path: String| {
        let url = format!("{base}/{}", path.trim_start_matches('/'));
        if rev.is_empty() {
            url
        } else {
            format!("{url}?v={rev}")
        }
    });
    env.add_filter("size_label", crate::helpers::number::size_label);

    #[cfg(debug_assertions)]
    let view_dir = view_dir.to_string();
    #[cfg(not(debug_assertions))]
    let _ = view_dir;

    env.set_loader(move |name| {
        if !bypass_overlay {
            if let Some(src) = crate::theme::overlay_source(name) {
                return Ok(Some(src));
            }
        }
        #[cfg(debug_assertions)]
        {
            minijinja::path_loader(&view_dir)(name)
        }
        #[cfg(not(debug_assertions))]
        {
            match crate::resources::view(&name.replace('\\', "/")) {
                Some(file) => std::str::from_utf8(file.as_ref())
                    .map(|s| Some(s.to_string()))
                    .map_err(|e| {
                        minijinja::Error::new(
                            minijinja::ErrorKind::InvalidOperation,
                            format!("템플릿 UTF-8 디코딩 오류: {e}"),
                        )
                    }),
                None => Ok(None),
            }
        }
    });
}

/// `/public/{*path}` 핸들러. 개발=디스크 / 운영=바이너리 내장 에셋(런타임 업로드 `uploads/`만 디스크).
pub async fn serve_public(Path(path): Path<String>) -> Response {
    let normalized = path.trim_start_matches('/').replace('\\', "/");
    if normalized.split('/').any(|seg| seg == "..") {
        return (StatusCode::BAD_REQUEST, "잘못된 경로").into_response();
    }
    let mime = mime_guess::from_path(&normalized).first_or_octet_stream();

    // 개발 모드: 모든 정적 파일을 디스크에서 실시간 서빙 / 운영: uploads만 디스크
    if cfg!(debug_assertions) || normalized.starts_with("uploads/") {
        let is_upload = normalized.starts_with("uploads/");
        return match tokio::fs::read(format!("public/{normalized}")).await {
            Ok(bytes) if is_upload => build_upload(mime.as_ref(), bytes),
            Ok(bytes) => build(mime.as_ref(), bytes, "public, max-age=3600"),
            Err(_) => (StatusCode::NOT_FOUND, "404 Not Found").into_response(),
        };
    }

    match crate::resources::public(&normalized) {
        Some(file) => build(mime.as_ref(), file.into_owned(), "public, max-age=86400"),
        None => (StatusCode::NOT_FOUND, "404 Not Found").into_response(),
    }
}

/// 사용자 업로드는 신뢰하지 않는다(저장형 XSS 방지): 활성 콘텐츠 타입은 octet-stream으로 바꾸고,
/// nosniff + sandbox CSP를 붙이며, 이미지 외에는 다운로드(attachment)로만 내려준다.
fn build_upload(mime: &str, body: Vec<u8>) -> Response {
    let active = matches!(
        mime,
        "text/html"
            | "application/xhtml+xml"
            | "image/svg+xml"
            | "text/xml"
            | "application/xml"
            | "text/javascript"
            | "application/javascript"
    );
    let safe_mime = if active {
        "application/octet-stream"
    } else {
        mime
    };
    let disposition = if safe_mime.starts_with("image/") {
        "inline"
    } else {
        "attachment"
    };
    let mut res = build(safe_mime, body, "public, max-age=3600");
    let h = res.headers_mut();
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        header::HeaderValue::from_static("sandbox; default-src 'none'"),
    );
    h.insert(
        header::CONTENT_DISPOSITION,
        header::HeaderValue::from_static(disposition),
    );
    res
}

fn build(mime: &str, body: Vec<u8>, cache: &str) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, cache)
        .body(Body::from(body))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}
