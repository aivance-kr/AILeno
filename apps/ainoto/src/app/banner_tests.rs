//! 배너·팝업 테스트 (이슈 #154). DB 필요: login_tests.rs 와 같은 환경.
//! 배너는 전역 뷰 값으로 퍼지므로 `with_app_exclusive` 로 돌리고 끝에 전역 값을 지운다.

use crate::app::login_tests::with_app_exclusive;
use crate::app::site_tests::{admin, Reset};
use axum::http::StatusCode;
use chrono::{Duration, FixedOffset, Utc};

const BASE: &str = "/admin/banners";

/// 지금부터 `hours` 시간 뒤를 폼 입력(KST)으로 만든다.
fn kst_after(hours: i64) -> String {
    let kst = FixedOffset::east_opt(9 * 3600).unwrap();
    (Utc::now() + Duration::hours(hours))
        .with_timezone(&kst)
        .format("%Y-%m-%dT%H:%M")
        .to_string()
}

fn form<'a>(
    kind: &'a str,
    title: &'a str,
    position: &'a str,
    enabled: bool,
    starts: &'a str,
    ends: &'a str,
) -> Vec<(&'a str, &'a str)> {
    let mut v = vec![
        ("kind", kind),
        ("title", title),
        ("content", "<p>본문내용</p>"),
        ("position", position),
        ("starts_at", starts),
        ("ends_at", ends),
        ("sort_order", "0"),
    ];
    if enabled {
        v.push(("enabled", "1"));
    }
    v
}

async fn count(pool: &crate::framework::db::DbPool) -> i64 {
    crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM banners")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn banner_screens_require_admin() {
    with_app_exclusive(|mut c, pool| async move {
        let _reset = Reset;
        assert_eq!(c.get(BASE).await.location(), Some("/admin/login"));
        let r = c
            .post(BASE, &form("banner", "x", "top", true, "", ""))
            .await;
        assert_ne!(r.status, StatusCode::OK);
        assert_eq!(count(&pool).await, 0);
        let mut a = admin(&c, &pool).await;
        assert_eq!(a.get(BASE).await.status, StatusCode::OK);
        assert_eq!(a.get(&format!("{BASE}/new")).await.status, StatusCode::OK);
    })
    .await;
}

#[tokio::test]
async fn banner_shows_only_at_its_position_when_enabled() {
    with_app_exclusive(|mut c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        a.post(BASE, &form("banner", "상단배너", "top", true, "", ""))
            .await;
        a.post(
            BASE,
            &form("banner", "홈상단배너", "home_top", true, "", ""),
        )
        .await;
        a.post(
            BASE,
            &form("banner", "홈하단배너", "home_bottom", true, "", ""),
        )
        .await;
        a.post(BASE, &form("banner", "숨김배너", "top", false, "", ""))
            .await;
        assert_eq!(count(&pool).await, 4);

        let login = c.fresh().get("/login").await.body;
        assert!(login.contains("상단배너"), "{login}");
        assert!(!login.contains("홈상단배너") && !login.contains("홈하단배너"));
        assert!(!login.contains("숨김배너"));
        assert!(login.contains("<p>본문내용</p>"));

        let home = c.get("/").await.body;
        assert!(home.contains("상단배너"), "{home}");
        let (t, b) = (home.find("홈상단배너"), home.find("홈하단배너"));
        assert!(t.is_some() && b.is_some() && t < b, "{home}");
        assert!(!home.contains("숨김배너"));
    })
    .await;
}

#[tokio::test]
async fn period_before_during_after() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        let (past, soon, later) = (kst_after(-48), kst_after(24), kst_after(48));
        let (past_end, future_start) = (kst_after(-24), kst_after(24));
        // 기간 중: 어제 시작, 모레 종료
        a.post(
            BASE,
            &form("banner", "기간중배너", "top", true, &past, &later),
        )
        .await;
        // 시작 전
        a.post(
            BASE,
            &form("banner", "시작전배너", "top", true, &future_start, &later),
        )
        .await;
        // 종료 후
        a.post(
            BASE,
            &form("banner", "종료후배너", "top", true, &past, &past_end),
        )
        .await;
        let _ = soon;
        assert_eq!(count(&pool).await, 3);
        let body = c.fresh().get("/login").await.body;
        assert!(body.contains("기간중배너"), "{body}");
        assert!(!body.contains("시작전배너"), "시작 전엔 안 보인다");
        assert!(!body.contains("종료후배너"), "종료 후엔 안 보인다");
    })
    .await;
}

#[tokio::test]
async fn popups_render_as_hidden_candidates_with_dialog_semantics() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        a.post(BASE, &form("popup", "첫팝업", "", true, "", ""))
            .await;
        a.post(BASE, &form("popup", "둘째팝업", "", true, "", ""))
            .await;
        a.post(BASE, &form("popup", "꺼진팝업", "", false, "", ""))
            .await;
        let body = c.fresh().get("/login").await.body;
        assert!(
            body.contains("첫팝업") && body.contains("둘째팝업"),
            "{body}"
        );
        assert!(!body.contains("꺼진팝업"));
        assert!(body.contains(r#"role="dialog""#) && body.contains(r#"aria-modal="true""#));
        assert!(body.contains("data-popup-today") && body.contains("/public/js/popup.js"));
        // 서버는 후보를 모두 숨긴 채로 보내고, 브라우저에서 하나만 연다
        assert!(
            !body.contains(r#"data-popup-layer>"#),
            "layer 는 hidden 이어야 한다"
        );
        assert_eq!(body.matches("data-popup-id=").count(), 2);
    })
    .await;
}

#[tokio::test]
async fn no_popup_markup_when_none_active() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        a.post(BASE, &form("popup", "꺼진팝업", "", false, "", ""))
            .await;
        let body = c.fresh().get("/login").await.body;
        assert!(!body.contains("popup.js") && !body.contains("data-popup-layer"));
    })
    .await;
}

#[tokio::test]
async fn invalid_input_is_rejected() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        let (s, e) = (kst_after(24), kst_after(1));
        for f in [
            form("ad", "종류오류", "top", true, "", ""),
            form("banner", "위치오류", "../etc", true, "", ""),
            form("banner", "", "top", true, "", ""),
            form("banner", "기간역전", "top", true, &s, &e),
            form("banner", "날짜오류", "top", true, "내일", ""),
        ] {
            let r = a.post(BASE, &f).await;
            assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
        }
        let mut bad = form("banner", "링크오류", "top", true, "", "");
        bad.push(("link_url", "javascript:alert(1)"));
        assert_eq!(
            a.post(BASE, &bad).await.status,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(count(&pool).await, 0);
    })
    .await;
}

#[tokio::test]
async fn script_in_content_is_stripped_on_render() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        let mut f = form("banner", "XSS배너", "top", true, "", "");
        f.retain(|(k, _)| *k != "content");
        f.push(("content", "<b>굵게</b><script>alert(1)</script>"));
        a.post(BASE, &f).await;
        let body = c.fresh().get("/login").await.body;
        assert!(body.contains("<b>굵게</b>"), "{body}");
        assert!(!body.contains("alert(1)"), "{body}");
    })
    .await;
}

#[tokio::test]
async fn toggle_edit_delete_reflect_immediately() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        a.post(BASE, &form("banner", "원래제목", "top", true, "", ""))
            .await;
        let id: i64 = crate::framework::dialect::query_scalar("SELECT id FROM banners")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            a.get(&format!("{BASE}/{id}/edit")).await.status,
            StatusCode::OK
        );
        a.post(
            &format!("{BASE}/{id}"),
            &form("banner", "바뀐제목", "top", true, "", ""),
        )
        .await;
        let body = c.fresh().get("/login").await.body;
        assert!(body.contains("바뀐제목") && !body.contains("원래제목"));
        a.post(&format!("{BASE}/{id}/toggle"), &[]).await;
        assert!(!c.fresh().get("/login").await.body.contains("바뀐제목"));
        a.post(&format!("{BASE}/{id}/toggle"), &[]).await;
        assert!(c.fresh().get("/login").await.body.contains("바뀐제목"));
        a.post(&format!("{BASE}/{id}/delete"), &[]).await;
        assert_eq!(count(&pool).await, 0);
        assert!(!c.fresh().get("/login").await.body.contains("바뀐제목"));
    })
    .await;
}
