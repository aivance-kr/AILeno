//! 소셜 로그인 테스트 (이슈 #145). DB 필요: login_tests.rs 와 같은 환경.

use crate::app::login_tests::{add_user, with_app};
use crate::app::services::account;
use crate::app::services::email_verification as ev;
use crate::app::services::social_auth::{
    link_account, linked_providers, resolve_login, unlink_account, LinkResult, LoginOutcome,
    UnlinkResult,
};
use crate::app::services::social_config::Provider;
use crate::app::services::social_profile::SocialProfile;
use crate::framework::db::DbPool;

/// 탈퇴하면 소셜 연동 행이 함께 지워진다
#[tokio::test]
async fn withdraw_removes_social_accounts() {
    with_app(|_c, pool| async move {
        let uid = add_user(&pool, "a@x.com", "active").await;
        crate::framework::dialect::query(
            "INSERT INTO social_accounts (user_id, provider, provider_user_id) VALUES (?, 'google', 'g-1')",
        )
        .bind(uid)
        .execute(&pool)
        .await
        .unwrap();

        assert!(account::withdraw_user(&pool, uid).await.unwrap());

        let n: i64 = crate::framework::dialect::query_scalar(
            "SELECT COUNT(*) FROM social_accounts WHERE user_id = ?",
        )
        .bind(uid)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 0);
    })
    .await;
}

fn profile(id: &str, email: &str) -> SocialProfile {
    SocialProfile {
        provider_user_id: id.to_string(),
        email: email.to_string(),
        nickname: "소셜회원".to_string(),
    }
}

async fn user_row(pool: &DbPool, id: i64) -> (String, String, bool) {
    let (status, hash, verified): (String, String, Option<chrono::DateTime<chrono::Utc>>) =
        crate::framework::dialect::query_as(
            "SELECT status, password_hash, email_verified_at FROM users WHERE id = ?",
        )
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap();
    (status, hash, verified.is_some())
}

async fn count(pool: &DbPool, sql: &str, id: i64) -> i64 {
    crate::framework::dialect::query_scalar(sql)
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn link_row(pool: &DbPool, uid: i64, provider: &str, pid: &str) {
    crate::framework::dialect::query(
        "INSERT INTO social_accounts (user_id, provider, provider_user_id) VALUES (?, ?, ?)",
    )
    .bind(uid)
    .bind(provider)
    .bind(pid)
    .execute(pool)
    .await
    .unwrap();
}

fn logged_in(o: LoginOutcome) -> i64 {
    match o {
        LoginOutcome::LoggedIn { user_id } => user_id,
        LoginOutcome::Rejected => panic!("로그인 거부됨"),
    }
}

/// 신규 가입은 active + 이메일 인증 + 빈 비밀번호 + 연동 행
#[tokio::test]
async fn new_user_is_active_and_verified() {
    with_app(|_c, pool| async move {
        let o = resolve_login(&pool, Provider::Google, &profile("g-1", "new@x.com"))
            .await
            .unwrap();
        let uid = logged_in(o);
        assert_eq!(
            user_row(&pool, uid).await,
            ("active".into(), String::new(), true)
        );
        assert_eq!(linked_providers(&pool, uid).await.unwrap(), vec!["google"]);
    })
    .await;
}

/// 연동 기준은 제공자 사용자 ID — 프로필 이메일이 바뀌어도 같은 사용자로 로그인
#[tokio::test]
async fn existing_link_logs_in_even_if_email_changed() {
    with_app(|_c, pool| async move {
        let uid = add_user(&pool, "a@x.com", "active").await;
        link_row(&pool, uid, "kakao", "k-1").await;
        let o = resolve_login(&pool, Provider::Kakao, &profile("k-1", "changed@x.com"))
            .await
            .unwrap();
        assert_eq!(logged_in(o), uid);
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM users WHERE id <> ?", uid).await,
            0
        );
    })
    .await;
}

/// 같은 이메일(대소문자 무관)의 active 회원은 자동 연동 후 로그인, 비밀번호는 유지
#[tokio::test]
async fn same_email_active_member_gets_linked() {
    with_app(|_c, pool| async move {
        let uid = add_user(&pool, "Mixed@X.com", "active").await;
        let o = resolve_login(&pool, Provider::Naver, &profile("n-1", "mixed@x.com"))
            .await
            .unwrap();
        assert_eq!(logged_in(o), uid);
        assert_eq!(linked_providers(&pool, uid).await.unwrap(), vec!["naver"]);
        assert!(!user_row(&pool, uid).await.1.is_empty(), "비밀번호 유지");
    })
    .await;
}

/// pending 선점 계정은 연동과 함께 활성화되고 비밀번호·인증 토큰이 무효화된다
#[tokio::test]
async fn pending_account_is_activated_and_password_cleared() {
    with_app(|_c, pool| async move {
        let uid = add_user(&pool, "p@x.com", "pending").await;
        ev::issue_verify_token(&pool, uid).await.unwrap();
        let other = add_user(&pool, "other@x.com", "pending").await;
        ev::issue_verify_token(&pool, other).await.unwrap();
        let o = resolve_login(&pool, Provider::Google, &profile("g-2", "p@x.com"))
            .await
            .unwrap();
        assert_eq!(logged_in(o), uid);
        assert_eq!(
            user_row(&pool, uid).await,
            ("active".into(), String::new(), true)
        );
        assert_eq!(
            count(
                &pool,
                "SELECT COUNT(*) FROM email_tokens WHERE user_id = ?",
                uid
            )
            .await,
            0
        );
        assert_eq!(linked_providers(&pool, uid).await.unwrap(), vec!["google"]);
        // 선점자가 정한 닉네임은 제공자 닉네임으로 바뀐다
        let nick: String =
            crate::framework::dialect::query_scalar("SELECT nickname FROM users WHERE id = ?")
                .bind(uid)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(nick, "소셜회원");
        // 다른 사용자의 토큰은 남는다
        assert_eq!(
            count(
                &pool,
                "SELECT COUNT(*) FROM email_tokens WHERE user_id = ?",
                other
            )
            .await,
            1
        );
    })
    .await;
}

/// 운영자 계정은 같은 이메일이어도 연동·로그인하지 않는다
#[tokio::test]
async fn admin_account_rejected_and_not_linked() {
    with_app(|_c, pool| async move {
        let uid = add_user(&pool, "admin@x.com", "active").await;
        crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
            .bind(uid)
            .execute(&pool)
            .await
            .unwrap();
        let o = resolve_login(&pool, Provider::Google, &profile("g-3", "admin@x.com"))
            .await
            .unwrap();
        assert!(matches!(o, LoginOutcome::Rejected));
        assert!(linked_providers(&pool, uid).await.unwrap().is_empty());
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM users WHERE id <> ?", uid).await,
            0
        );
        // 운영자 계정의 추가 연동도 거부
        let r = link_account(&pool, uid, Provider::Google, &profile("g-3", "admin@x.com"))
            .await
            .unwrap();
        assert_eq!(r, LinkResult::Rejected);
        assert!(linked_providers(&pool, uid).await.unwrap().is_empty());
    })
    .await;
}

/// 탈퇴 계정은 이메일이 익명화되어 같은 이메일로 새 계정이 생긴다
#[tokio::test]
async fn withdrawn_user_email_does_not_collide() {
    with_app(|_c, pool| async move {
        let old = add_user(&pool, "w@x.com", "active").await;
        assert!(account::withdraw_user(&pool, old).await.unwrap());
        let o = resolve_login(&pool, Provider::Kakao, &profile("k-9", "w@x.com"))
            .await
            .unwrap();
        let uid = logged_in(o);
        assert_ne!(uid, old);
        assert_eq!(user_row(&pool, uid).await.0, "active");
    })
    .await;
}

/// 같은 신규 프로필의 동시 요청 2건 → 사용자 1명, 둘 다 같은 사용자로 로그인
#[tokio::test]
async fn concurrent_new_signup_creates_one_user() {
    with_app(|_c, pool| async move {
        let p = profile("g-race", "race@x.com");
        let (a, b) = tokio::join!(
            resolve_login(&pool, Provider::Google, &p),
            resolve_login(&pool, Provider::Google, &p)
        );
        let (a, b) = (logged_in(a.unwrap()), logged_in(b.unwrap()));
        assert_eq!(a, b);
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM users WHERE id >= ?", 0).await,
            1
        );
        assert_eq!(
            count(
                &pool,
                "SELECT COUNT(*) FROM social_accounts WHERE user_id = ?",
                a
            )
            .await,
            1
        );
    })
    .await;
}

/// 다른 회원이 이미 연동한 제공자 계정은 추가 연동 불가, 같은 제공자 두 번째 연동도 불가
#[tokio::test]
async fn link_conflict_when_other_user_has_it() {
    with_app(|_c, pool| async move {
        let other = add_user(&pool, "o@x.com", "active").await;
        let me = add_user(&pool, "me@x.com", "active").await;
        link_row(&pool, other, "google", "g-o").await;

        let r = link_account(&pool, me, Provider::Google, &profile("g-o", "any@x.com"))
            .await
            .unwrap();
        assert_eq!(r, LinkResult::AlreadyLinkedToOther);

        // 프로필 이메일이 달라도 연동된다
        let r = link_account(&pool, me, Provider::Google, &profile("g-me", "diff@x.com"))
            .await
            .unwrap();
        assert_eq!(r, LinkResult::Linked);

        let r = link_account(&pool, me, Provider::Google, &profile("g-me2", "me@x.com"))
            .await
            .unwrap();
        assert_eq!(r, LinkResult::AlreadyHaveProvider);
        assert_eq!(linked_providers(&pool, me).await.unwrap(), vec!["google"]);
    })
    .await;
}

/// 비밀번호 없는 계정의 마지막 연동은 해제할 수 없다
#[tokio::test]
async fn unlink_last_method_blocked() {
    with_app(|_c, pool| async move {
        let uid = logged_in(
            resolve_login(&pool, Provider::Google, &profile("g-l", "l@x.com"))
                .await
                .unwrap(),
        );
        assert_eq!(
            unlink_account(&pool, uid, Provider::Google).await.unwrap(),
            UnlinkResult::LastLoginMethod
        );
        assert_eq!(
            unlink_account(&pool, uid, Provider::Naver).await.unwrap(),
            UnlinkResult::NotLinked
        );
        // 연동이 둘이면 하나는 해제 가능
        link_row(&pool, uid, "naver", "n-l").await;
        assert_eq!(
            unlink_account(&pool, uid, Provider::Google).await.unwrap(),
            UnlinkResult::Unlinked
        );
        assert_eq!(linked_providers(&pool, uid).await.unwrap(), vec!["naver"]);
    })
    .await;
}

/// 비밀번호가 있으면 마지막 연동도 해제할 수 있다
#[tokio::test]
async fn unlink_allowed_when_password_set() {
    with_app(|_c, pool| async move {
        let uid = add_user(&pool, "pw@x.com", "active").await;
        link_row(&pool, uid, "kakao", "k-pw").await;
        assert_eq!(
            unlink_account(&pool, uid, Provider::Kakao).await.unwrap(),
            UnlinkResult::Unlinked
        );
        assert!(linked_providers(&pool, uid).await.unwrap().is_empty());
    })
    .await;
}

/// 악센트·유사 문자 이메일은 DB 콜레이션상 같아도 기존 회원에 연동하지 않는다(계정 탈취 방지)
#[tokio::test]
async fn accented_email_variant_is_not_linked() {
    with_app(|_c, pool| async move {
        let victim = add_user(&pool, "victim@example.com", "active").await;
        for (i, email) in ["víctim@example.com", "vıctim@example.com"]
            .iter()
            .enumerate()
        {
            let o = resolve_login(
                &pool,
                Provider::Google,
                &profile(&format!("g-acc-{i}"), email),
            )
            .await
            .unwrap();
            if let LoginOutcome::LoggedIn { user_id } = o {
                // 콜레이션이 구분하는 DB(PostgreSQL 등)에서는 별개의 신규 회원이 된다
                assert_ne!(user_id, victim, "피해자 계정으로 로그인되면 안 된다");
            }
        }
        assert!(linked_providers(&pool, victim).await.unwrap().is_empty());
        assert_eq!(
            count(
                &pool,
                "SELECT COUNT(*) FROM social_accounts WHERE user_id = ?",
                victim
            )
            .await,
            0
        );
    })
    .await;
}

/// 연동돼 있어도 운영자이거나 active 가 아니면 로그인하지 않는다
#[tokio::test]
async fn existing_link_to_admin_or_inactive_rejected() {
    with_app(|_c, pool| async move {
        let admin = add_user(&pool, "ad@x.com", "active").await;
        link_row(&pool, admin, "google", "g-ad").await;
        crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
            .bind(admin)
            .execute(&pool)
            .await
            .unwrap();
        let o = resolve_login(&pool, Provider::Google, &profile("g-ad", "ad@x.com"))
            .await
            .unwrap();
        assert!(matches!(o, LoginOutcome::Rejected));

        let pending = add_user(&pool, "pe@x.com", "pending").await;
        link_row(&pool, pending, "kakao", "k-pe").await;
        let o = resolve_login(&pool, Provider::Kakao, &profile("k-pe", "pe@x.com"))
            .await
            .unwrap();
        assert!(matches!(o, LoginOutcome::Rejected));
    })
    .await;
}

/// 같은 이메일 회원이 같은 제공자의 다른 계정을 이미 연동했으면 덮어쓰지 않고 거부한다
#[tokio::test]
async fn same_email_member_with_other_account_of_provider_rejected() {
    with_app(|_c, pool| async move {
        let uid = add_user(&pool, "dup@x.com", "active").await;
        link_row(&pool, uid, "naver", "n-old").await;
        let o = resolve_login(&pool, Provider::Naver, &profile("n-new", "dup@x.com"))
            .await
            .unwrap();
        assert!(matches!(o, LoginOutcome::Rejected));
        let n: i64 = crate::framework::dialect::query_scalar(
            "SELECT COUNT(*) FROM social_accounts WHERE provider_user_id = 'n-new'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 0);
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM users WHERE id <> ?", uid).await,
            0
        );
    })
    .await;
}
