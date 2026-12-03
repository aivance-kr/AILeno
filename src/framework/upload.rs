use crate::framework::core::AppError;
use axum::body::Bytes;
use std::path::{Path, PathBuf};
use tokio::fs;
use uuid::Uuid;

/// 업로드 파일이 저장되는 웹 루트(정적 서빙 루트)
const PUBLIC_ROOT: &str = "public";

/// 앱 오리진에서 실행될 수 있는 활성 콘텐츠 확장자 — 저장 거부 (저장형 XSS 방지)
const BLOCKED_EXTENSIONS: &[&str] = &[
    "html", "htm", "xhtml", "svg", "xml", "js", "mjs", "php", "phtml", "shtml",
];

#[derive(Clone, Debug)]
pub struct UploadedFile {
    pub filename: String,
    pub content_type: String,
    pub bytes: Bytes,
}

impl UploadedFile {
    pub fn size(&self) -> usize {
        self.bytes.len()
    }

    /// 소문자 확장자(영숫자만 허용). 없으면 빈 문자열.
    pub fn extension(&self) -> String {
        Path::new(&self.filename)
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_lowercase())
            .filter(|s| s.chars().all(|c| c.is_ascii_alphanumeric()))
            .unwrap_or_default()
    }

    pub fn is_valid_ext(&self, allowed: &[&str]) -> bool {
        let ext = self.extension();
        !ext.is_empty() && allowed.iter().any(|a| a.eq_ignore_ascii_case(&ext))
    }

    pub fn is_valid_mime(&self, allowed: &[&str]) -> bool {
        allowed
            .iter()
            .any(|a| self.content_type.eq_ignore_ascii_case(a))
    }

    /// `public/<sub_dir>/<uuid>.<ext>`로 저장하고 웹 경로(`/public/<sub_dir>/<uuid>.<ext>`)를 반환한다.
    pub async fn store(&self, sub_dir: &str) -> Result<String, AppError> {
        let sub = sub_dir.trim_matches('/');
        if sub.split('/').any(|seg| seg == ".." || seg.is_empty()) {
            return Err(AppError::msg("유효하지 않은 업로드 경로입니다."));
        }
        let ext = self.extension();
        if BLOCKED_EXTENSIONS.contains(&ext.as_str()) {
            return Err(AppError::Status(
                axum::http::StatusCode::UNPROCESSABLE_ENTITY,
                format!("허용되지 않는 파일 형식입니다: .{ext}"),
            ));
        }
        let name = if ext.is_empty() {
            Uuid::new_v4().to_string()
        } else {
            format!("{}.{}", Uuid::new_v4(), ext)
        };

        let dir: PathBuf = Path::new(PUBLIC_ROOT).join(sub);
        fs::create_dir_all(&dir)
            .await
            .map_err(|e| AppError::msg(format!("업로드 폴더 생성 실패: {e}")))?;
        fs::write(dir.join(&name), &self.bytes)
            .await
            .map_err(|e| AppError::msg(format!("파일 저장 실패: {e}")))?;

        Ok(format!("/{PUBLIC_ROOT}/{sub}/{name}"))
    }
}
