# Redis·파일 세션 저장소 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: superpowers:executing-plans. Steps use checkbox syntax.

**Goal:** `SESSION_DRIVER=redis|file` 추가, 불필요한 세션 재저장 제거.

**Architecture:** 저장소마다 파일 하나에 `tower-sessions` `SessionStore`를 구현하고 `App::run`이 설정으로 고른다.
재저장 수정은 `AppSession`과 `Ctx` 추출부에서 한다.

**Tech Stack:** tower-sessions 0.13, redis 1.x (기존), tokio::fs, tempfile(테스트)

**Spec:** `docs/superpowers/specs/2026-12-09-session-redis-file-design.md`

## Global Constraints
- 새 의존성 추가 금지.
- 기본 드라이버 `mysql` 유지.
- `cargo fmt` · `clippy -D warnings` · `cargo test` · `check --release` 통과.
- 세션 ID·데이터는 로그에 남기지 않는다.

## Review Focus
- 사용 중인 사용자는 60초 갱신으로 만료되지 않아야 한다.
- 설정 경로에 다른 파일이 있어도 정리 작업이 지우지 않아야 한다.
- 손상된 세션 파일은 500이 아니라 "세션 없음"이어야 한다.
- 쓰기 중인 새 파일을 정리 작업이 지우지 않아야 한다.
- `SESSION_FILE_PATH`가 `public/` 아래면 부팅을 거부해야 한다.

### Task 1: 재저장 제거 + 비활성 만료 유지
> 같은 수정이 #58로 dev에 먼저 머지되어 이 PR에서는 제외했다.
**Files:** Modify `src/framework/core.rs`; Test `src/framework/integration_tests.rs`

**Interfaces:** Produces `AppSession::touch(&self, now_ts: i64) -> ()` (`_touched_at`, 간격 `TOUCH_INTERVAL_SECS: i64 = 60`)

- [ ] 실패 테스트: 저장 횟수를 세는 `SessionStore`로
  `unchanged_page_view_does_not_rewrite_session` (같은 쿠키 두 번째 GET → 저장 0회),
  `touch_writes_again_only_after_interval` (59초 → 미변경, 60초 → 변경),
  `flash_is_still_consumed_once`
- [ ] 실행해 실패 확인: `cargo test session`
- [ ] 구현: `remove`/`get_flashdata`는 `get_value`로 존재할 때만 삭제, `Ctx` 추출의 GET 웹 블록에서 `touch`
- [ ] 통과 확인 후 커밋 `🐛 fix: 변경 없는 요청의 세션 재저장 제거`

### Task 2: Redis 저장소
**Files:** Create `src/framework/session_redis.rs`; Modify `mod.rs`, `config.rs`, `core.rs`

**Interfaces:** Produces `RedisSessionStore::connect(url: &str, prefix: &str) -> Result<Self, redis::RedisError>`, `SessionDriver::Redis`

- [ ] 실패 테스트 (`TEST_REDIS_URL`, 캐시 테스트와 같은 건너뜀/CI 실패 규칙):
  create→load→save→delete 왕복, 만료 레코드는 `load` None, 같은 ID `create`는 새 ID, 키가 `session:{prefix}`로 시작
- [ ] 구현: `SET NX PX` / `SET PX` / `GET` / `DEL`, TTL ≤ 0이면 저장하지 않고 삭제
- [ ] `SessionDriver::parse("redis")` 테스트 갱신, `run()` 연결 실패 시 `exit(1)`
- [ ] 통과 확인 후 커밋 `✨ feat: Redis 세션 저장소 추가`

### Task 3: 파일 저장소
**Files:** Create `src/framework/session_file.rs`; Modify `mod.rs`, `config.rs`, `core.rs`, `.gitignore`

**Interfaces:** Produces `FileSessionStore::open(dir: impl Into<PathBuf>) -> std::io::Result<Self>`,
`delete_expired(&self) -> std::io::Result<u64>`, `SessionDriver::File`, `AppConfig::session_file_path: String`

- [ ] 실패 테스트: 왕복, 만료 무시·삭제, ID 충돌 시 새 ID, 권한 0700/0600, 손상 파일 → None,
  남의 파일은 정리에서 보존, 방금 만든 불완전 파일 보존, `public/` 하위 경로 거부
- [ ] 구현: 파일명 `{id}.session`, `create`는 `create_new`, `save`는 임시 파일 후 `rename`,
  해석 불가 파일은 60초 지난 것만 삭제
- [ ] `run()`에서 MySQL·파일이 10분 정리 루프 공유, `.gitignore`에 `/storage/`
- [ ] 통과 확인 후 커밋 `✨ feat: 파일 세션 저장소 추가`

### Task 4: 문서와 최종 검증
**Files:** `.env.example`, `CLAUDE.md`, `README.md`, `.claude/rules/app-api.md`,
`docs/book/src/reference/config.md`, `docs/book/src/reference/session.md`

- [ ] 드라이버 4종, `SESSION_FILE_PATH`, Redis 퇴출 정책 주의, 파일은 단일 서버 전용
- [ ] 각 드라이버로 서버를 띄워 로그인 상태 유지 확인
- [ ] `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo check --release`, `cargo test`, `trail check`
- [ ] 커밋 `📝 docs: 세션 드라이버 문서 갱신`
