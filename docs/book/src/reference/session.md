# 세션과 플래시

```rust
ctx.session.set("user_id", 123).await?;
let uid: Option<i64> = ctx.session.get("user_id").await;
ctx.session.remove("user_id").await?;
ctx.session.regenerate().await?;   // 로그인 직후, user_id 저장 전에 호출 (세션 고정 방어)
ctx.session.destroy().await;       // 로그아웃
ctx.session.set_flashdata("success", "저장되었습니다.").await?; // 다음 1회 요청 후 소멸
```

템플릿에서는 `{{ flash.success }}` / `{{ flash.error }}`로 읽습니다.

## 저장소

| `SESSION_DRIVER` | 설명 |
|------------------|------|
| `mysql` (기본) | `sessions` 테이블을 부팅 시 자동 생성. 재시작·다중 인스턴스에서도 유지. 만료 세션은 10분마다 삭제 |
| `memory` | DB 불필요. 재시작 시 초기화되며 단일 인스턴스 개발용 |

관련 설정: `SESSION_LIFETIME_HOURS`, `SESSION_SECURE`, `SESSION_SAME_SITE`(`strict` 기본). `/api` 하위는 세션·CSRF·플래시를 쓰지 않는 무상태 영역입니다.
