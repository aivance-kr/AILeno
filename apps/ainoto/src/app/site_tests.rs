//! 사이트 설정 서비스·화면 테스트 (이슈 #153). DB 필요: login_tests.rs 와 같은 환경.
//! 설정은 프로세스 전역 뷰 값으로 퍼지므로 저장하는 테스트는 `with_app_exclusive` 로 돌리고 끝에 전역 값을 지운다.

use crate::app::login_tests::with_app_exclusive;
use crate::app::services::site;
use crate::framework::config::AppConfig;
use axum::http::StatusCode;

/// 테스트가 패닉해도 전역 값을 지운다
struct Reset;
impl Drop for Reset {
    fn drop(&mut self) {
        site::reset_for_tests();
    }
}

#[tokio::test]
async fn defaults_when_no_settings() {
    with_app_exclusive(|mut c, pool| async move {
        let _reset = Reset;
        site::refresh(&pool).await.unwrap();
        let base = AppConfig::get().app_name.clone();
        assert_eq!(site::site_name(), base);
        let r = c.get("/").await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(r.body.contains(&base), "기본 사이트명이 보여야 한다");
    })
    .await;
}

#[tokio::test]
async fn save_and_refresh_reflect_immediately() {
    with_app_exclusive(|mut c, pool| async move {
        let _reset = Reset;
        site::set_setting(&pool, "site_name", Some("회사소개"))
            .await
            .unwrap();
        site::refresh(&pool).await.unwrap();
        assert_eq!(site::site_name(), "회사소개");
        let r = c.get("/").await;
        assert!(r.body.contains("회사소개"), "{}", r.body);
        // 값을 지우면 기본값으로 돌아온다
        site::set_setting(&pool, "site_name", None).await.unwrap();
        site::refresh(&pool).await.unwrap();
        assert_eq!(site::site_name(), AppConfig::get().app_name);
    })
    .await;
}

#[tokio::test]
async fn blank_value_deletes_row() {
    with_app_exclusive(|_c, pool| async move {
        let _reset = Reset;
        site::set_setting(&pool, "footer_text", Some("문구"))
            .await
            .unwrap();
        let n = |pool: crate::framework::db::DbPool| async move {
            crate::framework::dialect::query_scalar::<i64>(
                "SELECT COUNT(*) FROM site_settings WHERE setting_key = 'footer_text'",
            )
            .fetch_one(&pool)
            .await
            .unwrap()
        };
        assert_eq!(n(pool.clone()).await, 1);
        site::set_setting(&pool, "footer_text", Some(""))
            .await
            .unwrap();
        assert_eq!(n(pool).await, 0);
    })
    .await;
}

#[tokio::test]
async fn load_returns_enabled_menus_in_order() {
    with_app_exclusive(|_c, pool| async move {
        let _reset = Reset;
        for (label, url, order, enabled) in [
            ("셋째", "https://c.test/x", 3, true),
            ("첫째", "/about", 1, true),
            ("숨김", "/hidden", 2, false),
        ] {
            crate::framework::dialect::query(
                "INSERT INTO menus (label, url, sort_order, enabled) VALUES (?, ?, ?, ?)",
            )
            .bind(label)
            .bind(url)
            .bind(order)
            .bind(enabled)
            .execute(&pool)
            .await
            .unwrap();
        }
        let s = site::load(&pool).await.unwrap();
        let got: Vec<_> = s
            .menus
            .iter()
            .map(|m| (m.label.as_str(), m.external))
            .collect();
        assert_eq!(got, [("첫째", false), ("셋째", true)]);
    })
    .await;
}

#[test]
fn validate_link_rejects_dangerous() {
    for bad in [
        "javascript:alert(1)",
        "//evil.test",
        "data:text/html,x",
        "ftp://x.test",
        "/a b",
        "https://",
        "https://a.test/ x",
        "",
        "   ",
        "mailto:a@b.test",
        "/a?x=1",
    ] {
        assert!(site::validate_link(bad).is_err(), "{bad:?} 가 통과했다");
    }
    assert_eq!(site::validate_link(" /about ").unwrap(), "/about");
    assert_eq!(
        site::validate_link("https://a.test/x").unwrap(),
        "https://a.test/x"
    );
    assert!(site::is_external("HTTPS://a.test"));
    assert!(!site::is_external("/about"));
}

#[test]
fn validate_sns_limits() {
    let p = |l: &str, u: &str| (l.to_string(), u.to_string());
    let seven: Vec<_> = (0..7)
        .map(|i| p(&format!("n{i}"), "https://a.test"))
        .collect();
    assert!(site::validate_sns(&seven).is_err());
    assert!(site::validate_sns(&[p(&"가".repeat(21), "https://a.test")]).is_err());
    assert!(site::validate_sns(&[p("x", "javascript:alert(1)")]).is_err());
    assert!(site::validate_sns(&[p("x", "/내부")]).is_err());
    assert!(site::validate_sns(&[p("이름만", "")]).is_err());
    // 둘 다 빈 쌍은 건너뛴다
    let ok = site::validate_sns(&[p("", ""), p("블로그", "https://b.test"), p(" ", " ")]).unwrap();
    assert_eq!(ok.len(), 1);
    assert_eq!(ok[0].label, "블로그");
}

#[test]
fn validate_site_name_and_footer_bounds() {
    assert!(site::validate_site_name(&"가".repeat(61)).is_err());
    assert!(site::validate_site_name("   ").is_err());
    assert_eq!(site::validate_site_name(" 회사 ").unwrap(), "회사");
    assert!(site::validate_footer(&"가".repeat(501)).is_err());
    assert_eq!(site::validate_footer("a\r\nb").unwrap(), "a\nb");
}
