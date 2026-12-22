use crate::core::AppError;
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

/// 같은 형식을 가리키는 MIME 별칭 → `infer`가 쓰는 이름
const MIME_ALIASES: &[(&str, &str)] = &[
    ("image/jpg", "image/jpeg"),
    ("image/pjpeg", "image/jpeg"),
    ("image/x-png", "image/png"),
    ("image/x-ms-bmp", "image/bmp"),
    ("image/x-icon", "image/vnd.microsoft.icon"),
    ("image/heic", "image/heif"),
    ("audio/mp3", "audio/mpeg"),
    ("audio/wav", "audio/x-wav"),
    ("audio/wave", "audio/x-wav"),
    ("audio/flac", "audio/x-flac"),
    ("audio/aiff", "audio/x-aiff"),
    ("audio/mp4", "audio/m4a"),
    ("audio/x-m4a", "audio/m4a"),
    ("video/avi", "video/x-msvideo"),
    ("application/x-zip-compressed", "application/zip"),
    ("application/x-pdf", "application/pdf"),
    ("application/x-gzip", "application/gzip"),
];

/// 매개변수(`; charset=..`)를 떼고 소문자로 바꾼 뒤 별칭을 통일한다.
fn normalize_mime(mime: &str) -> String {
    let base = mime
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    MIME_ALIASES
        .iter()
        .find(|(alias, _)| *alias == base)
        .map_or(base, |(_, name)| name.to_string())
}

/// 내용의 시그니처로 반드시 식별되어야 하는 형식인지.
/// 이미지·음성·영상은 `infer`가 모르는 형식이라도 확인할 수 없으므로 거부 대상으로 본다.
fn has_signature(mime: &str) -> bool {
    ["image/", "audio/", "video/"]
        .iter()
        .any(|kind| mime.starts_with(kind))
        || (infer::is_mime_supported(mime) && !mime.starts_with("text/"))
}

/// 문서 형식이 일반 컨테이너(ZIP, OLE)로만 감지된 경우인지. 예: docx → ZIP, hwp → OLE
fn is_container_of(detected: &str, declared: &str) -> bool {
    let office = |names: &[&str]| names.iter().any(|name| declared.contains(name));
    // `infer`가 직접 구분하는 형식(pdf 등)을 컨테이너로 위장한 경우는 통과시키지 않는다
    let unknown = declared.starts_with("application/") && !infer::is_mime_supported(declared);
    match detected {
        "application/zip" => unknown || office(&["openxmlformats", "opendocument", "epub"]),
        "application/x-ole-storage" => {
            unknown || office(&["msword", "ms-excel", "ms-powerpoint", "ms-outlook"])
        }
        _ => false,
    }
}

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

    /// 파일 앞부분(시그니처)으로 알아낸 실제 MIME. 텍스트처럼 시그니처가 없는 형식은 `None`.
    pub fn detected_mime(&self) -> Option<&'static str> {
        infer::get(&self.bytes).map(|kind| kind.mime_type())
    }

    /// 클라이언트가 보낸 MIME과 파일 내용이 모두 허용 목록에 맞는지 검사한다.
    ///
    /// 내용에서 형식을 알아낼 수 없으면 선언된 MIME이 시그니처 없는 형식(csv, txt 등)일 때만 통과한다.
    pub fn is_valid_mime(&self, allowed: &[&str]) -> bool {
        let declared = normalize_mime(&self.content_type);
        let is_allowed = |mime: &str| allowed.iter().any(|a| normalize_mime(a) == mime);
        if !is_allowed(&declared) {
            return false;
        }
        match self.detected_mime() {
            Some(detected) => {
                is_allowed(&normalize_mime(detected)) || is_container_of(detected, &declared)
            }
            None => !has_signature(&declared),
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
    const JPEG: &[u8] = b"\xff\xd8\xff\xe0\0\x10JFIF";
    const PDF: &[u8] = b"%PDF-1.7\n";
    const ZIP: &[u8] = b"PK\x03\x04\x14\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";
    const OLE: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";
    const DOCX_MIME: &str =
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document";

    fn upload(content_type: &str, bytes: &'static [u8]) -> UploadedFile {
        UploadedFile {
            filename: "file".into(),
            content_type: content_type.into(),
            bytes: Bytes::from_static(bytes),
        }
    }

    #[test]
    fn matching_content_is_accepted() {
        assert!(upload("image/png", PNG).is_valid_mime(&["image/png", "image/jpeg"]));
        assert!(upload("application/pdf", PDF).is_valid_mime(&["application/pdf"]));
        assert_eq!(upload("", JPEG).detected_mime(), Some("image/jpeg"));
    }

    #[test]
    fn aliases_and_parameters_are_normalized() {
        assert!(upload("image/jpg", JPEG).is_valid_mime(&["image/jpeg"]));
        assert!(upload("image/jpeg", JPEG).is_valid_mime(&["image/jpg"]));
        assert!(upload("application/x-zip-compressed", ZIP).is_valid_mime(&["application/zip"]));
        assert!(upload("Text/CSV; charset=utf-8", b"a,b\n1,2").is_valid_mime(&["text/csv"]));
    }

    #[test]
    fn disguised_content_is_rejected() {
        let images = &["image/png", "image/jpeg"];
        assert!(!upload("image/png", b"<script>alert(1)</script>").is_valid_mime(images));
        assert!(!upload("image/png", b"<?php system('id');").is_valid_mime(images));
        assert!(!upload("image/png", PDF).is_valid_mime(images));
        assert!(!upload("image/png", b"").is_valid_mime(images));
        assert!(!upload("application/pdf", ZIP).is_valid_mime(&["application/pdf"]));
        assert!(!upload("text/plain", ZIP).is_valid_mime(&["text/plain"]));
    }

    #[test]
    fn declared_type_must_still_be_allowed() {
        assert!(!upload("application/octet-stream", PNG).is_valid_mime(&["image/png"]));
    }

    #[test]
    fn text_without_signature_is_accepted() {
        assert!(upload("text/plain", "안녕하세요".as_bytes()).is_valid_mime(&["text/plain"]));
        assert!(upload("application/json", b"{}").is_valid_mime(&["application/json"]));
    }

    #[test]
    fn office_documents_in_generic_containers_are_accepted() {
        assert!(upload(DOCX_MIME, ZIP).is_valid_mime(&[DOCX_MIME]));
        assert!(upload("application/msword", OLE).is_valid_mime(&["application/msword"]));
        assert!(upload("application/x-hwp", OLE).is_valid_mime(&["application/x-hwp"]));
    }
}
