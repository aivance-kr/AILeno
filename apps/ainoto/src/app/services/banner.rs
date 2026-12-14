//! 배너·팝업 (이슈 #154). 배너는 위치별로, 팝업은 한 번에 하나만 보이게 한다.
//! 노출 대상은 사이트 스냅샷(`site::SiteSnapshot`)에 실려 전역 뷰 값 `site.banners` 로 퍼진다.
//! "오늘 하루 보지 않기"는 서버에 쿠키 API 가 없어 `public/js/popup.js` 가 브라우저 쿠키로 처리한다.

use crate::app::models::banner::Banner;
use crate::app::services::{html_sanitizer, site};
use crate::framework::db::DbPool;
use crate::framework::dialect;
use chrono::{DateTime, FixedOffset, NaiveDateTime, TimeZone, Utc};
use serde::Serialize;

pub const KIND_BANNER: &str = "banner";
pub const KIND_POPUP: &str = "popup";
/// 배너를 놓을 수 있는 위치. 팝업은 위치가 `POPUP_POSITION` 하나뿐이다.
pub const BANNER_POSITIONS: [(&str, &str); 3] = [
    ("top", "모든 페이지 본문 위"),
    ("home_top", "홈 상단"),
    ("home_bottom", "홈 하단"),
];
pub const POPUP_POSITION: &str = "center";
pub const MAX_BANNERS: i64 = 50;
/// 화면에 실어 보내는 팝업 후보 수. 브라우저에서 "오늘 하루 보지 않기"로 숨긴 것을 건너뛰고 첫 번째만 띄운다.
pub const MAX_POPUP_CANDIDATES: usize = 5;
pub const MAX_TITLE: usize = 200;
pub const MAX_CONTENT: usize = 20_000;
pub const MAX_IMAGE_BYTES: usize = 2 * 1024 * 1024;

const KST_SECS: i32 = 9 * 3600;
const FORM_FMT: &str = "%Y-%m-%dT%H:%M";

#[derive(Debug)]
pub enum BannerError {
    TooMany,
    Db(sqlx::Error),
}

impl From<sqlx::Error> for BannerError {
    fn from(e: sqlx::Error) -> Self {
        BannerError::Db(e)
    }
}

/// 화면에 그리는 한 건. 본문은 정화를 마친 HTML 이다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BannerView {
    pub id: i64,
    pub title: String,
    pub html: String,
    pub image_path: Option<String>,
    pub link_url: Option<String>,
    pub external: bool,
}

/// 지금 보여줄 배너·팝업.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ActiveBanners {
    pub top: Vec<BannerView>,
    pub home_top: Vec<BannerView>,
    pub home_bottom: Vec<BannerView>,
    pub popups: Vec<BannerView>,
}

fn view(b: &Banner) -> BannerView {
    BannerView {
        id: b.id,
        title: b.title.clone(),
        html: html_sanitizer::sanitize(&b.content),
        image_path: b.image_path.clone().filter(|p| !p.is_empty()),
        link_url: b.link_url.clone().filter(|u| !u.is_empty()),
        external: b.link_url.as_deref().is_some_and(site::is_external),
    }
}

/// 켜져 있고 `now` 가 기간 안(시작 시각 포함, 종료 시각 제외)이면 true.
pub fn is_active(b: &Banner, now: DateTime<Utc>) -> bool {
    b.enabled && b.starts_at.is_none_or(|s| now >= s) && b.ends_at.is_none_or(|e| now < e)
}

/// 순서(`sort_order`, `id`)대로 정렬된 전체 목록에서 `now` 에 보여줄 것만 골라 위치별로 나눈다.
pub fn select_active(all: &[Banner], now: DateTime<Utc>) -> ActiveBanners {
    let mut out = ActiveBanners::default();
    for b in all.iter().filter(|b| is_active(b, now)) {
        match (b.kind.as_str(), b.position.as_str()) {
            (KIND_POPUP, _) if out.popups.len() < MAX_POPUP_CANDIDATES => out.popups.push(view(b)),
            (KIND_BANNER, "top") => out.top.push(view(b)),
            (KIND_BANNER, "home_top") => out.home_top.push(view(b)),
            (KIND_BANNER, "home_bottom") => out.home_bottom.push(view(b)),
            _ => {}
        }
    }
    out
}

/// 사이트 스냅샷용: 지금 보여줄 배너·팝업을 읽는다.
pub async fn load_active(pool: &DbPool, now: DateTime<Utc>) -> Result<ActiveBanners, sqlx::Error> {
    let rows: Vec<Banner> =
        dialect::query_as("SELECT * FROM banners WHERE enabled = ? ORDER BY sort_order, id")
            .bind(true)
            .fetch_all(pool)
            .await?;
    Ok(select_active(&rows, now))
}

pub async fn list(pool: &DbPool) -> Result<Vec<Banner>, sqlx::Error> {
    dialect::query_as::<Banner>("SELECT * FROM banners ORDER BY sort_order, id")
        .fetch_all(pool)
        .await
}

pub async fn find(pool: &DbPool, id: i64) -> Result<Option<Banner>, sqlx::Error> {
    dialect::query_as::<Banner>("SELECT * FROM banners WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// 폼 검증을 마친 입력.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    pub kind: String,
    pub title: String,
    pub content: String,
    pub link_url: Option<String>,
    pub position: String,
    pub enabled: bool,
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    pub sort_order: i32,
}

pub async fn insert(
    pool: &DbPool,
    i: &Input,
    image_path: Option<&str>,
) -> Result<i64, BannerError> {
    let n: i64 = dialect::query_scalar("SELECT COUNT(*) FROM banners")
        .fetch_one(pool)
        .await?;
    if n >= MAX_BANNERS {
        return Err(BannerError::TooMany);
    }
    let id = dialect::insert_id(
        "INSERT INTO banners (kind, title, content, image_path, link_url, position, enabled, \
         starts_at, ends_at, sort_order) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&i.kind)
    .bind(&i.title)
    .bind(&i.content)
    .bind(image_path.map(str::to_string))
    .bind(&i.link_url)
    .bind(&i.position)
    .bind(i.enabled)
    .bind(i.starts_at)
    .bind(i.ends_at)
    .bind(i.sort_order)
    .fetch(pool)
    .await?;
    Ok(id as i64)
}

/// `image_path` 가 `None` 이면 기존 이미지를 유지하고, `Some(None)` 이면 지운다.
pub async fn update(
    pool: &DbPool,
    id: i64,
    i: &Input,
    image_path: Option<Option<&str>>,
) -> Result<(), sqlx::Error> {
    let mut sql = String::from(
        "UPDATE banners SET kind = ?, title = ?, content = ?, link_url = ?, position = ?, \
         enabled = ?, starts_at = ?, ends_at = ?, sort_order = ?, updated_at = CURRENT_TIMESTAMP",
    );
    if image_path.is_some() {
        sql.push_str(", image_path = ?");
    }
    sql.push_str(" WHERE id = ?");
    let q = dialect::query(&sql)
        .bind(&i.kind)
        .bind(&i.title)
        .bind(&i.content)
        .bind(&i.link_url)
        .bind(&i.position)
        .bind(i.enabled)
        .bind(i.starts_at)
        .bind(i.ends_at)
        .bind(i.sort_order);
    let q = match image_path {
        Some(p) => q.bind(p.map(str::to_string)),
        None => q,
    };
    q.bind(id).execute(pool).await?;
    Ok(())
}

pub async fn set_enabled(pool: &DbPool, id: i64, enabled: bool) -> Result<(), sqlx::Error> {
    dialect::query("UPDATE banners SET enabled = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?")
        .bind(enabled)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn delete(pool: &DbPool, id: i64) -> Result<(), sqlx::Error> {
    dialect::query("DELETE FROM banners WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

pub fn validate_kind(raw: &str) -> Result<String, &'static str> {
    match raw.trim() {
        KIND_BANNER => Ok(KIND_BANNER.to_string()),
        KIND_POPUP => Ok(KIND_POPUP.to_string()),
        _ => Err("종류는 배너 또는 팝업이어야 합니다."),
    }
}

/// 위치는 화이트리스트로만 받는다. 팝업은 `center` 로 고정한다.
pub fn validate_position(kind: &str, raw: &str) -> Result<String, &'static str> {
    if kind == KIND_POPUP {
        return Ok(POPUP_POSITION.to_string());
    }
    let v = raw.trim();
    BANNER_POSITIONS
        .iter()
        .find(|(k, _)| *k == v)
        .map(|(k, _)| (*k).to_string())
        .ok_or("배너 위치를 선택하세요.")
}

pub fn validate_title(raw: &str) -> Result<String, &'static str> {
    let v = raw.trim();
    if v.is_empty() {
        return Err("제목을 입력하세요.");
    }
    if v.chars().count() > MAX_TITLE || v.chars().any(char::is_control) {
        return Err("제목은 200자 이하여야 합니다.");
    }
    Ok(v.to_string())
}

/// 본문(HTML): 비어 있어도 되지만 2만 자 이하. 정화는 노출 시점에 한다.
pub fn validate_content(raw: &str) -> Result<String, &'static str> {
    let v = raw.trim();
    if v.chars().count() > MAX_CONTENT {
        return Err("본문은 20,000자 이하여야 합니다.");
    }
    Ok(v.to_string())
}

/// 링크: 비어 있으면 없음. 아니면 내부 경로 또는 http(s) 주소.
pub fn validate_link(raw: &str) -> Result<Option<String>, String> {
    let v = raw.trim();
    if v.is_empty() {
        return Ok(None);
    }
    site::validate_link(v)
        .map(Some)
        .map_err(|m| format!("링크: {m}"))
}

/// 한국 시간(KST) 입력(`2026-12-14T09:00`)을 UTC 로 바꾼다. 빈 값은 "제한 없음".
pub fn parse_kst(raw: &str) -> Result<Option<DateTime<Utc>>, &'static str> {
    let v = raw.trim();
    if v.is_empty() {
        return Ok(None);
    }
    let naive = NaiveDateTime::parse_from_str(v, FORM_FMT)
        .or_else(|_| NaiveDateTime::parse_from_str(v, "%Y-%m-%dT%H:%M:%S"))
        .map_err(|_| "날짜는 연-월-일 시:분 형식이어야 합니다.")?;
    let kst = FixedOffset::east_opt(KST_SECS).expect("KST 오프셋");
    let local = kst
        .from_local_datetime(&naive)
        .single()
        .ok_or("날짜가 올바르지 않습니다.")?;
    Ok(Some(local.with_timezone(&Utc)))
}

/// UTC 값을 폼 입력용 KST 문자열로 바꾼다.
pub fn format_kst(t: Option<DateTime<Utc>>) -> String {
    let kst = FixedOffset::east_opt(KST_SECS).expect("KST 오프셋");
    t.map(|t| t.with_timezone(&kst).format(FORM_FMT).to_string())
        .unwrap_or_default()
}

/// 시작·종료가 모두 있으면 종료가 시작보다 뒤여야 한다.
pub fn validate_period(
    starts: Option<DateTime<Utc>>,
    ends: Option<DateTime<Utc>>,
) -> Result<(), &'static str> {
    match (starts, ends) {
        (Some(s), Some(e)) if e <= s => Err("종료 일시는 시작 일시보다 뒤여야 합니다."),
        _ => Ok(()),
    }
}

const IMAGE_EXTS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];
const IMAGE_MIMES: [&str; 3] = ["image/png", "image/jpeg", "image/webp"];

/// 배너 이미지: png·jpg·webp, 2MB 이하, 매직 바이트가 확장자와 맞아야 한다.
pub fn validate_image(f: &crate::framework::upload::UploadedFile) -> Result<(), String> {
    let ext = f.extension();
    if !IMAGE_EXTS.contains(&ext.as_str()) || !f.is_valid_mime(&IMAGE_MIMES) {
        return Err("이미지는 png, jpg, webp 만 올릴 수 있습니다.".to_string());
    }
    if f.size() == 0 || f.size() > MAX_IMAGE_BYTES {
        return Err("이미지는 2MB 이하만 올릴 수 있습니다.".to_string());
    }
    if !crate::app::services::upload::image_magic_ok(&ext, &f.bytes) {
        return Err("이미지 파일이 올바르지 않습니다.".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn banner(kind: &str, pos: &str, enabled: bool) -> Banner {
        Banner {
            id: 1,
            kind: kind.into(),
            title: "t".into(),
            content: "<p>c</p>".into(),
            image_path: None,
            link_url: None,
            position: pos.into(),
            enabled,
            starts_at: None,
            ends_at: None,
            sort_order: 0,
            created_at: at("2026-01-01T00:00:00Z"),
            updated_at: at("2026-01-01T00:00:00Z"),
        }
    }

    #[test]
    fn period_start_inclusive_end_exclusive() {
        let mut b = banner(KIND_BANNER, "top", true);
        b.starts_at = Some(at("2026-12-10T00:00:00Z"));
        b.ends_at = Some(at("2026-12-20T00:00:00Z"));
        assert!(!is_active(&b, at("2026-12-09T23:59:59Z")), "시작 전");
        assert!(is_active(&b, at("2026-12-10T00:00:00Z")), "시작 시각 포함");
        assert!(is_active(&b, at("2026-12-19T23:59:59Z")), "기간 중");
        assert!(!is_active(&b, at("2026-12-20T00:00:00Z")), "종료 시각 제외");
        assert!(!is_active(&b, at("2026-12-21T00:00:00Z")), "종료 후");
    }

    #[test]
    fn open_ended_and_disabled() {
        let now = at("2026-12-14T00:00:00Z");
        assert!(is_active(&banner(KIND_BANNER, "top", true), now));
        assert!(!is_active(&banner(KIND_BANNER, "top", false), now));
        let mut b = banner(KIND_BANNER, "top", true);
        b.ends_at = Some(at("2026-12-15T00:00:00Z"));
        assert!(is_active(&b, now), "시작 제한 없음");
        b.ends_at = None;
        b.starts_at = Some(at("2026-12-13T00:00:00Z"));
        assert!(is_active(&b, now), "종료 제한 없음");
    }

    #[test]
    fn select_splits_by_position_and_caps_popups() {
        let now = at("2026-12-14T00:00:00Z");
        let mut all = vec![
            banner(KIND_BANNER, "top", true),
            banner(KIND_BANNER, "home_top", true),
            banner(KIND_BANNER, "home_bottom", true),
            banner(KIND_BANNER, "nowhere", true),
            banner(KIND_BANNER, "top", false),
        ];
        for _ in 0..7 {
            all.push(banner(KIND_POPUP, POPUP_POSITION, true));
        }
        let a = select_active(&all, now);
        assert_eq!(a.top.len(), 1);
        assert_eq!(a.home_top.len(), 1);
        assert_eq!(a.home_bottom.len(), 1);
        assert_eq!(a.popups.len(), MAX_POPUP_CANDIDATES);
    }

    #[test]
    fn content_is_sanitized_on_render() {
        let mut b = banner(KIND_BANNER, "top", true);
        b.content =
            r#"<b>공지</b><script>alert(1)</script><img src="/x.png" onerror="x()">"#.into();
        let v = view(&b);
        assert!(v.html.contains("<b>공지</b>"));
        assert!(
            !v.html.contains("script") && !v.html.contains("onerror"),
            "{}",
            v.html
        );
    }

    #[test]
    fn kst_roundtrip_and_offset() {
        let t = parse_kst("2026-12-14T09:00").unwrap().unwrap();
        assert_eq!(t, at("2026-12-14T00:00:00Z"), "KST 09:00 = UTC 00:00");
        assert_eq!(format_kst(Some(t)), "2026-12-14T09:00");
        assert_eq!(parse_kst("  ").unwrap(), None);
        assert!(parse_kst("내일").is_err());
        assert!(parse_kst("2026-13-40T99:00").is_err());
    }

    #[test]
    fn period_must_be_ordered() {
        let (a, b) = (at("2026-12-10T00:00:00Z"), at("2026-12-11T00:00:00Z"));
        assert!(validate_period(Some(a), Some(b)).is_ok());
        assert!(validate_period(Some(b), Some(a)).is_err());
        assert!(validate_period(Some(a), Some(a)).is_err());
        assert!(validate_period(None, Some(a)).is_ok());
        assert!(validate_period(Some(a), None).is_ok());
    }

    #[test]
    fn position_whitelist() {
        assert_eq!(validate_position(KIND_BANNER, "top").unwrap(), "top");
        assert!(validate_position(KIND_BANNER, "../etc").is_err());
        assert!(validate_position(KIND_BANNER, "center").is_err());
        assert_eq!(validate_position(KIND_POPUP, "아무거나").unwrap(), "center");
        assert!(validate_kind("ad").is_err());
    }

    #[test]
    fn link_rules() {
        assert_eq!(validate_link(" ").unwrap(), None);
        assert_eq!(
            validate_link("/page/a").unwrap().as_deref(),
            Some("/page/a")
        );
        assert!(validate_link("javascript:alert(1)").is_err());
        assert!(validate_link("//evil.test").is_err());
    }
}
