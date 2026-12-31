# 세션과 플래시

```rust
ctx.session.set("user_id", 123).await?;
let uid: Option<i64> = ctx.session.get("user_id").await;
ctx.session.remove("user_id").await?;
ctx.session.regenerate().await?;   // 로그인 직후, user_id 저장 전에 호출 (세션 고정 방어)
ctx.session.destroy().await;       // 로그아웃
ctx.session.set_flashdata("success", "저장되었습니다.").await?; // 다음 1회 요청 후 소멸
ctx.redirect_with("/posts", "success", "저장되었습니다.").await       // 플래시 + 이동을 한 번에
```

템플릿에서는 `{{ flash.success }}` / `{{ flash.error }}`로 읽습니다.

## 저장소

| `SESSION_DRIVER` | 설명 |
|------------------|------|
| `database` (기본, 옛 이름 `mysql` 도 받음) | MySQL·MariaDB·PostgreSQL·SQLite 모두 `sessions` 테이블을 부팅 시 자동 생성. 재시작·다중 인스턴스에서도 유지. 만료 세션은 10분마다 삭제 |
| `redis` | `redis` feature 로 빌드해야 합니다. `REDIS_URL`을 캐시와 함께 씁니다. 키는 `session:{CACHE_PREFIX}{id}`, 만료는 Redis TTL. 다중 인스턴스 공유 |
| `file` | `SESSION_FILE_PATH`(기본 `storage/sessions`)에 세션당 파일 하나. 재시작 후에도 유지되지만 **단일 서버 전용**. 만료 파일은 10분마다 삭제 |
| `memory` | DB 불필요. 재시작 시 초기화되며 단일 인스턴스 개발용 |

- `redis`: 메모리 퇴출 정책(`maxmemory-policy`)이 켜진 서버에서는 만료 전에 세션이 지워져 로그아웃될 수 있습니다. 연결할 수 없으면 서버가 시작되지 않습니다.
- `file`: 서버 실행 계정이 쓸 수 있는 디렉터리여야 합니다. 새로 만들 때 디렉터리는 0700, 파일은 0600이며 `public/` 아래 경로는 거부합니다. 속도를 높이기 위한 선택지는 아닙니다.

## 저장 시점과 만료

세션은 내용이 바뀔 때만 저장합니다. 비활동 만료(`SESSION_LIFETIME_HOURS`)는 `Ctx`를 받는 웹 요청(`/api` 제외)에서 60초 간격으로 연장하므로 실제 만료는 최대 60초 이를 수 있습니다. `Ctx`를 쓰지 않는 핸들러는 세션을 바꾸지 않는 한 만료를 연장하지 않습니다.

관련 설정: `SESSION_LIFETIME_HOURS`, `SESSION_SECURE`, `SESSION_SAME_SITE`(`strict` 기본). `/api` 하위는 세션·CSRF·플래시를 쓰지 않는 무상태 영역입니다.
