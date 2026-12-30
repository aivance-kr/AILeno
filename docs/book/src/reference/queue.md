# 큐 · 크론

(`crates/aileno/src/worker.rs`)

## Job

```bash
cargo spark make:job SendEmail
```

```rust
ctx.dispatch(SendEmailJob { to, subject }).await;
```

- Job 구조체는 `Serialize + Deserialize`가 필수이고 `fn name() -> &'static str`은 한 번 정하면 **바꾸지 않습니다**.
- 작업은 `queue_jobs` 테이블(부팅 시 자동 생성)에 JSON으로 저장되는 **영속 큐**입니다.
- 재시작 후에도 실행되려면 `main.rs`에서 `run()` 전에 `app.register_job::<SendEmailJob>()`로 등록합니다.
- 실패하면 지수 백오프(1, 2, 4…초, 상한 1시간)로 `max_retries()`(기본 2)회 재시도하고, 초과하면 `status='dead'`로 남습니다(`last_error` 확인).
- 점유 후 5분 안에 끝나지 않으면 다른 워커가 되찾으므로 **at-least-once** — Job은 멱등하게 작성하세요.

## 크론

```rust
let scheduler = Scheduler::new()
    .cron("nightly-cleanup", "0 0 3 * * *", |state| async move {
        // 매일 03:00:00
    });
app.with_scheduler(scheduler);
```

표현식은 **초를 포함한 6~7자리**입니다. `cron_locks` 테이블의 `(이름, 예정시각)` 락으로 다중 인스턴스에서도 회차당 1회만 실행됩니다. 락 획득 실패·DB 오류 시 해당 회차는 건너뛰며, 실행 중 인스턴스가 죽으면 그 회차는 재실행되지 않습니다.

## 종료할 때

SIGTERM·Ctrl+C 를 받으면 새 작업과 새 회차를 시작하지 않고, 실행 중인 것을 `SHUTDOWN_TIMEOUT_SECS`(기본 10초)까지 기다립니다.

- 시간 안에 못 끝난 Job 은 다음 `.await` 지점에서 중단되고 큐로 돌아가 바로 다시 실행할 수 있게 됩니다. 끊긴 실행은 재시도 횟수에 넣지 않으며, 다음 실행은 처음부터 시작합니다.
- 시간 안에 못 끝난 크론은 중단되고 그 회차의 락을 지웁니다. 끊긴 회차는 재실행하지 않고 다음 회차부터 실행합니다.
- `.await` 없이 계산만 하는 코드는 중단할 수 없습니다. 이 Job 은 점유가 만료된 뒤(5분) 다시 실행됩니다.
