//! 소셜 로그인 테스트 (이슈 #145). DB 필요: login_tests.rs 와 같은 환경.

use crate::app::login_tests::{add_user, with_app};
use crate::app::services::account;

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
