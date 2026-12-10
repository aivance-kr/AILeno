//! 테마 업로드·활성화·폴백 통합 테스트 (이슈 #116). DB 필요: login_tests.rs 와 같은 환경.
//! 오버레이는 프로세스 전역이라 테마 테스트는 `with_app_exclusive`(쓰기 락)로 다른 앱 테스트와 겹치지 않게 하고, 끝에서 항상 기본으로 되돌린다.

use crate::app::login_tests::{add_user, with_app_exclusive as with_app, Client, Res};
use crate::app::services::theme::{self as svc, THEME_ASSET_DIR, THEME_DIR};
use aileno::theme::set_overlay;
use sqlx::MySqlPool;
use std::io::Write;
use std::path::Path;
use zip::write::SimpleFileOptions;

const PW: &str = "password123";
const MARKER: &str = "THEME-MARKER";
const BASE: &str = "<html><head>{% block title %}{% endblock %}{% block head %}{% endblock %}</head>\
<body>THEME-MARKER{% block nav %}{% endblock %}{% block content %}{% endblock %}{% block scripts %}{% endblock %}</body></html>";

/// 종료(패닉 포함) 시 오버레이 복원 및 디스크 정리. 쓰기 락을 쥔 본문 안에서 만든다.
struct Guard {
    slugs: Vec<&'static str>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        set_overlay(None);
        let _ = std::fs::remove_file(Path::new(THEME_DIR).join("evil.html"));
        let _ = std::fs::remove_file(Path::new(THEME_ASSET_DIR).join("evil.html"));
        for s in &self.slugs {
            let _ = std::fs::remove_dir_all(Path::new(THEME_DIR).join(s));
            let _ = std::fs::remove_dir_all(Path::new(THEME_ASSET_DIR).join(s));
        }
        let _ = std::fs::remove_dir(THEME_DIR);
        let _ = std::fs::remove_dir(THEME_ASSET_DIR);
    }
}

fn guard(slugs: &[&'static str]) -> Guard {
    let g = Guard {
        slugs: slugs.to_vec(),
    };
    set_overlay(None);
    // 이전 실패 실행의 잔여물 제거
    let _ = std::fs::remove_file(Path::new(THEME_DIR).join("evil.html"));
    for s in &g.slugs {
        let _ = std::fs::remove_dir_all(Path::new(THEME_DIR).join(s));
        let _ = std::fs::remove_dir_all(Path::new(THEME_ASSET_DIR).join(s));
    }
    g
}

fn build(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data) in entries {
        w.start_file(*name, SimpleFileOptions::default()).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn good_zip() -> Vec<u8> {
    build(&[
        ("views/layouts/base.html", BASE.as_bytes()),
        ("public/css/style.css", b"body{}"),
    ])
}

async fn login_admin(c: &mut Client, pool: &MySqlPool) {
    let id = add_user(pool, "root@test.dev", "active").await;
    sqlx::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    let r = c
        .post(
            "/admin/login",
            &[("email", "root@test.dev"), ("password", PW)],
        )
        .await;
    assert_eq!(r.location(), Some("/admin"));
}

async fn count(pool: &MySqlPool, sql: &str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

async fn upload(c: &mut Client, slug: &str, zip: &[u8]) -> Res {
    c.post_multipart(
        "/admin/themes",
        &[("slug", slug), ("name", "테스트"), ("version", "1.0.0")],
        &[("file", "t.zip", "application/zip", zip)],
        false,
    )
    .await
}

/// 업로드가 검증 단계에서 거부됐음을 확인한다(CSRF 실패 등으로 vacuous 통과 방지): 리다이렉트 + 에러 플래시.
async fn assert_rejected(c: &mut Client, r: Res, msg: &str) {
    assert!(r.status.is_redirection(), "{} {}", r.status, r.body);
    let page = c.get("/admin/themes/new").await;
    assert!(
        page.body.contains(msg),
        "기대 메시지 '{msg}' 없음: {}",
        page.body
    );
}

async fn theme_id(pool: &MySqlPool, slug: &str) -> u64 {
    sqlx::query_scalar("SELECT id FROM themes WHERE slug = ?")
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn guest_cannot_reach_theme_admin() {
    with_app(|mut c, pool| async move {
        let _g = guard(&[]);
        for p in ["/admin/themes", "/admin/themes/new"] {
            assert_eq!(c.get(p).await.location(), Some("/admin/login"), "{p}");
        }
        let r = c.post("/admin/themes/1/activate", &[]).await;
        assert_eq!(r.location(), Some("/admin/login"));
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM themes WHERE active = 1").await,
            1
        );
    })
    .await;
}

#[tokio::test]
async fn upload_installs_inactive_theme_and_activation_changes_layout() {
    with_app(|mut c, pool| async move {
        let _g = guard(&["t-upload"]);
        login_admin(&mut c, &pool).await;
        upload(&mut c, "t-upload", &good_zip()).await;
        let (active, builtin): (bool, bool) =
            sqlx::query_as("SELECT active, builtin FROM themes WHERE slug = 't-upload'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(!active && !builtin, "업로드는 비활성");
        assert!(Path::new("storage/themes/t-upload/views/layouts/base.html").is_file());
        assert!(Path::new("public/uploads/themes/t-upload/css/style.css").is_file());
        assert!(!c.get("/").await.body.contains(MARKER));

        let id = theme_id(&pool, "t-upload").await;
        let r = c.post(&format!("/admin/themes/{id}/activate"), &[]).await;
        assert_eq!(r.location(), Some("/admin/themes"));
        let home = c.get("/").await;
        assert_eq!(home.status, 200, "{}", home.body);
        assert!(home.body.contains(MARKER), "{}", home.body);

        let did = theme_id(&pool, "default").await;
        c.post(&format!("/admin/themes/{did}/activate"), &[]).await;
        let home = c.get("/").await;
        assert_eq!(home.status, 200);
        assert!(!home.body.contains(MARKER));
    })
    .await;
}

#[tokio::test]
async fn partial_theme_falls_back_for_other_pages() {
    with_app(|mut c, pool| async move {
        let _g = guard(&["t-partial"]);
        login_admin(&mut c, &pool).await;
        sqlx::query("INSERT INTO boards (slug, name) VALUES ('free', '자유')")
            .execute(&pool)
            .await
            .unwrap();
        upload(&mut c, "t-partial", &good_zip()).await;
        let id = theme_id(&pool, "t-partial").await;
        c.post(&format!("/admin/themes/{id}/activate"), &[]).await;
        let r = c.get("/b/free").await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(r.body.contains(MARKER), "base 는 테마");
        assert!(
            r.body.contains("자유"),
            "게시판 본문은 기본 템플릿 폴백: {}",
            r.body
        );
    })
    .await;
}

#[tokio::test]
async fn invalid_zip_leaves_nothing_behind() {
    with_app(|mut c, pool| async move {
        let _g = guard(&["evil", "t-bad"]);
        login_admin(&mut c, &pool).await;
        let before = count(&pool, "SELECT COUNT(*) FROM themes").await;
        let slip = build(&[
            ("views/layouts/base.html", BASE.as_bytes()),
            ("public/css/style.css", b"body{}"),
            ("views/../../evil.html", b"x"),
        ]);
        let r = upload(&mut c, "evil", &slip).await;
        assert_rejected(&mut c, r, "허용되지 않는 경로입니다").await;
        let missing = build(&[("views/layouts/base.html", BASE.as_bytes())]);
        let r = upload(&mut c, "t-bad", &missing).await;
        assert_rejected(&mut c, r, "필수 파일이 없습니다").await;
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM themes").await, before);
        for s in ["evil", "t-bad"] {
            assert!(!Path::new(THEME_DIR).join(s).exists(), "{s}");
            assert!(!Path::new(THEME_ASSET_DIR).join(s).exists(), "{s}");
        }
        assert!(!Path::new(THEME_DIR).join("evil.html").exists());
        assert!(!Path::new(THEME_ASSET_DIR).join("evil.html").exists());
    })
    .await;
}

#[tokio::test]
async fn duplicate_slug_and_reserved_slug_rejected() {
    with_app(|mut c, pool| async move {
        let _g = guard(&["t-dup"]);
        login_admin(&mut c, &pool).await;
        upload(&mut c, "t-dup", &good_zip()).await;
        let before = count(&pool, "SELECT COUNT(*) FROM themes").await;
        let hash: String = sqlx::query_scalar("SELECT hash FROM themes WHERE slug = 't-dup'")
            .fetch_one(&pool)
            .await
            .unwrap();
        let other = build(&[
            (
                "views/layouts/base.html",
                b"{% block content %}OTHER{% endblock %}",
            ),
            ("public/css/style.css", b"b{}"),
        ]);
        let r = upload(&mut c, "t-dup", &other).await;
        assert_rejected(&mut c, r, "이미 사용 중인 슬러그입니다").await;
        let r = upload(&mut c, "default", &good_zip()).await;
        assert_rejected(&mut c, r, "예약된 슬러그입니다").await;
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM themes").await, before);
        let h2: String = sqlx::query_scalar("SELECT hash FROM themes WHERE slug = 't-dup'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(hash, h2);
        let base = std::fs::read_to_string("storage/themes/t-dup/views/layouts/base.html").unwrap();
        assert_eq!(base, BASE, "첫 테마 파일 불변");
        assert!(!Path::new(THEME_DIR).join("default").exists());
    })
    .await;
}

#[tokio::test]
async fn cannot_delete_active_or_builtin() {
    with_app(|mut c, pool| async move {
        let _g = guard(&["t-del"]);
        login_admin(&mut c, &pool).await;
        upload(&mut c, "t-del", &good_zip()).await;
        let id = theme_id(&pool, "t-del").await;
        c.post(&format!("/admin/themes/{id}/activate"), &[]).await;
        c.post(&format!("/admin/themes/{id}/delete"), &[]).await;
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM themes WHERE slug = 't-del'").await,
            1,
            "활성 삭제 불가"
        );
        let did = theme_id(&pool, "default").await;
        c.post(&format!("/admin/themes/{did}/delete"), &[]).await;
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM themes WHERE slug = 'default'").await,
            1,
            "내장 삭제 불가"
        );
        assert!(Path::new("storage/themes/t-del").is_dir());
        // 비활성이 되면 삭제된다
        c.post(&format!("/admin/themes/{did}/activate"), &[]).await;
        c.post(&format!("/admin/themes/{id}/delete"), &[]).await;
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM themes WHERE slug = 't-del'").await,
            0
        );
        assert!(!Path::new("storage/themes/t-del").exists());
    })
    .await;
}

#[tokio::test]
async fn missing_theme_dir_falls_back_to_default() {
    with_app(|mut c, pool| async move {
        let _g = guard(&["t-gone"]);
        login_admin(&mut c, &pool).await;
        upload(&mut c, "t-gone", &good_zip()).await;
        let id = theme_id(&pool, "t-gone").await;
        c.post(&format!("/admin/themes/{id}/activate"), &[]).await;
        assert!(c.get("/").await.body.contains(MARKER));
        std::fs::remove_dir_all("storage/themes/t-gone").unwrap();
        svc::apply_active(&pool).await.unwrap();
        let home = c.get("/").await;
        assert_eq!(home.status, 200, "{}", home.body);
        assert!(!home.body.contains(MARKER));
    })
    .await;
}

#[tokio::test]
async fn admin_pages_ignore_theme_overlay() {
    with_app(|mut c, pool| async move {
        let _g = guard(&["t-admin"]);
        login_admin(&mut c, &pool).await;
        upload(&mut c, "t-admin", &good_zip()).await;
        let id = theme_id(&pool, "t-admin").await;
        c.post(&format!("/admin/themes/{id}/activate"), &[]).await;
        assert!(c.get("/").await.body.contains(MARKER));
        let admin = c.get("/admin").await;
        assert_eq!(admin.status, 200, "{}", admin.body);
        assert!(!admin.body.contains(MARKER));
        let list = c.get("/admin/themes").await;
        assert_eq!(list.status, 200);
        assert!(!list.body.contains(MARKER));
    })
    .await;
}

/// (서비스 레벨) 없는 id 는 거부하고 기존 활성을 유지, 존재하는 id 는 정확히 1개만 활성.
/// 전역 오버레이를 바꾸므로 다른 테마 테스트와 같이 쓰기 락 + 복원 가드 아래에서 실행한다.
#[tokio::test]
async fn activate_missing_id_keeps_current_active() {
    with_app(|_c, pool| async move {
        let _g = guard(&[]);
        assert!(!svc::activate(&pool, 999_999).await.unwrap());
        let active: Vec<(String,)> = sqlx::query_as("SELECT slug FROM themes WHERE active = 1")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(active, [("default".to_string(),)]);
        let dark = svc::list(&pool)
            .await
            .unwrap()
            .into_iter()
            .find(|t| t.slug == "dark")
            .unwrap();
        assert!(svc::activate(&pool, dark.id).await.unwrap());
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM themes WHERE active = 1").await,
            1
        );
    })
    .await;
}
