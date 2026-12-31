# 공개 API 감사 (0.5.0 준비)

이슈 [#354](https://github.com/aivance-kr/AILeno/issues/354) 1단계 산출물이다. 운영자가 D1~D7 을 권고대로 승인했고(2026-12-31) 5단계에서 실행했다. 아래 분류와 표는 실행 전 상태를 기준으로 쓴 기록이다.

- 기준: AILeno dev `d5259e1` (0.4.0)
- 사용처 기준: AINoto dev `a9f4fe9`, AIVoca dev (2026-12-31 확인)

## 요약

`lib.rs` 의 `pub mod` 27개, `testing` feature, 크레이트 루트 재노출 3개를 모두 센 결과다.

| 제안 | 항목 수 | 뜻 |
|---|---|---|
| 유지 | 71 | 소비처가 직접 쓰거나, 유지 항목의 시그니처에 드러난다 |
| 축소 | 38 | 소비처가 없고 앱용 문서에도 없다. `pub(crate)` 또는 비공개로 내린다 |
| 결정 필요 | 24 | 소비처는 없지만 앱용 문서에 있거나 확장 지점이다. 아래 D1~D7 |
| 합계 | 133 | |

실행 결과: 유지 83, 축소 46, `jwt` feature 뒤로 4. 아래 멤버 후보와 `Cache::new` 도 내렸다. breaking 전체 목록은 `crates/aileno/semver-approved.txt` 에 있다.

모듈 7개(`assets`, `cors`, `force_https`, `security_headers`, `session_file`, `session_redis`, `session_store`)가 공개 표면에서 통째로 사라져 `pub mod` 는 20개가 됐다. `redis`, `tower-http` 타입도 공개 시그니처에서 사라져, 두 크레이트의 메이저 업데이트가 앱에 breaking 으로 번지지 않는다.

## 결정 필요

| 번호 | 항목 | 쟁점 | 권고 |
|---|---|---|---|
| D1 | `jwt` 의 `Claims`, `create_jwt`, `revoke_jwt`, `JwtAuthFilter` | 문서(api-jwt)에 있지만 쓰는 앱이 없다. `Ctx::jwt_user`, `Ctx::revoke_jwt` 도 함께 묶인다 | **feature 뒤로**: `jwt` feature(기본 꺼짐). `jsonwebtoken` 의존성도 선택으로 바뀐다 |
| D2 | `cache::CacheStore`, `Cache::new` | 앱이 캐시 저장소를 직접 구현하는 유일한 통로다. 문서에 없고 쓰는 앱도 없다 | **축소**: 필요해지면 다시 여는 것은 breaking 이 아니다 |
| D3 | `theme` 의 `generation`, `asset_base`, `is_active`, `asset_rev`, `overlay_source` | 앱은 `set_overlay` 만 부른다. 나머지는 동작 설명으로만 문서에 나온다 | **축소**: 템플릿 함수 `theme_asset` 으로 충분하다 |
| D4 | `dialect::interval`, `dialect::EPOCH_NOW` | 문서에 있지만 쓰는 앱이 없다. `interval` 은 SQLite 빌드에 아예 없어 백엔드를 바꾸면 컴파일이 깨진다 | **축소**: 시각 계산은 `utc_ago`·`utc_after` 로 통일 |
| D5 | `config::env_bool`, `dialect::quote_ident`, `helpers::number`(모듈), `helpers::number::size_label` | 쓰는 앱이 없다. `env_bool` 은 `env`·`env_num` 과 한 벌, `quote_ident` 는 앱이 만든 SQL 의 식별자 보호용, `size_label` 은 0.4.0 에서 추가됐고 AINoto 가 같은 함수를 따로 갖고 있다 | **유지** |
| D6 | `prelude` 의 5개 | 문서가 안내하지만 어느 소비처도 쓰지 않는다 | **유지**: 원본이 유지 항목이라 비용이 거의 없다 |
| D7 | `validation` 의 `Validator`, `RuleFn`, `Locale` | `Validator::register_rule`(커스텀 규칙)과 `validate_with`(언어 지정)가 문서에 있다. 쓰는 앱은 없다 | **유지**: 커스텀 규칙의 유일한 통로다 |

모두 권고대로 승인됐다. 최종 분류는 유지 83, 축소 46, feature 뒤로 4 다.

## 멤버 단위 축소 후보

타입은 유지하고 메서드·필드만 내리는 후보다. 소비처가 없고 문서에도 없다. 위 합계에는 넣지 않았다.

| 멤버 | 이유 |
|---|---|
| `AppState::jinja_env`, `AppState::base_jinja_env` | 코어 렌더링 내부용. `minijinja::Environment` 를 노출한다 |
| `App::into_router_with_store` | 코어 테스트용. `tower_sessions` 타입을 노출한다 |
| `App::queue_handle` | 코어에서만 언급된다 |
| `JobQueue::try_dispatch` | `worker` 안에서만 언급된다 |
| `RealtimeHub::sse_stream` | 앱은 `Ctx::sse` 를 쓴다 |

`AppSession::for_test` 는 `#[doc(hidden)]` 이라 표에 없다. `aileno-wasm` 테스트가 쓰므로 `pub` 을 유지한다.

## 외부 크레이트 타입 노출

공개 시그니처에 드러나는 외부 크레이트다. 이 크레이트들의 breaking 업데이트는 aileno 의 breaking 이 된다.

| 크레이트 | 노출 위치 | 축소 뒤 |
|---|---|---|
| `axum`·`http`·`bytes` | 핸들러, 응답, 업로드 | 남음 (`axum` 은 재노출) |
| `sqlx` | `db`, `dialect`, `resources` | 남음 |
| `serde`·`serde_json` | `Ctx`, `AppSession`, `Cache`, `Job` | 남음 |
| `minijinja` | `view_globals`, `AppState`, `assets` | `view_globals` 의 `Value` 만 남음 |
| `tokio`·`futures-core` | `RealtimeHub::subscribe`·`sse_stream` | `subscribe` 의 `Receiver` 만 남음 |
| `redis` | `RedisCache`, `RedisSessionStore` | 사라짐 |
| `tower-http` | `cors::build_cors_layer` | 사라짐 |
| `tower-sessions` | `App::into_router_with_store` | 멤버 후보까지 내리면 사라짐 |

## 의존성 분리 검토 (4단계)

항상 컴파일되던 의존성을 같은 기준으로 봤다. "줄어드는 수"는 그 의존성만 뺐을 때 함께 사라지는 크레이트 수다(Linux 대상, `cargo metadata` 로 계산). `cargo tree` 로 세면 `aileno` 기본 빌드는 266개에서 256개로 줄었다.

| 의존성 | 줄어드는 수 | 쓰는 곳 | 판단 | 이유 |
|---|---|---|---|---|
| `redis` | 10 | `cache`, `session_redis` | **지금 분리** (`redis` feature, 기본 꺼짐) | 두 드라이버 모두 기본값이 아니고, 경계가 두 파일로 분명하다 |
| `jsonwebtoken` | 23 | `jwt`, `core` | 5단계에서 분리함 (`jwt` feature, 기본 꺼짐) | `jwt` feature 분리가 이미 승인됐고 공개 표면 변경이라 5단계 PR 에 묶는다 |
| `clap` | 12 | `cli` | 유지 | `cargo spark` 가 모든 앱의 기본 기능이다 |
| `tracing-subscriber` | 8 | 로그 초기화 | 유지 | 요청 로그가 기본 기능이다 |
| `infer` | 4 | `upload` | 유지 | 업로드 내용 검사를 끌 수 있게 하면 보안이 약해진다 |
| `cron` | 3 | `worker` | 유지 | 줄어드는 양이 적고 큐·스케줄러와 한 모듈이다 |
| `argon2` | 3 | `core`, 재노출 | 유지 | `make:auth` 생성 코드가 재노출 경로를 쓴다 |
| `mime_guess` | 2 | `assets` | 유지 | 정적 파일 응답에 필요하다 |
| `regex` | 1 | `validation` | 유지 | `regex_match` 규칙에 필요하고 줄어드는 양이 거의 없다 |
| `tower-http` | 1 | 패닉 처리, CORS | 유지 | 패닉 처리는 항상 켜져 있다 |
| `axum`, `sqlx`, `tower-sessions`, `minijinja` | 2~38 | 전체 | 유지 | 프레임워크의 뼈대다 |

나머지 직접 의존성은 빼도 줄어드는 크레이트가 없다.

`redis` feature 를 끄면 `session_redis` 모듈과 `cache::RedisCache` 는 공개 표면에서 사라진다. `SessionDriver::Redis`, `CacheDriver::Redis`, `AppConfig::redis_url` 은 남는다. 설정값이 feature 에 따라 "모르는 값"이 되지 않고, 부팅 때 이유를 알려 주며 거부하기 위해서다.

## 조사 방법과 한계

- 항목은 rustdoc JSON 에서 뽑았다. MySQL·PostgreSQL·SQLite 백엔드를 각각 뽑아 비교했고, 차이는 `dialect::interval`(SQLite 에 없음) 하나다.
- 사용처 숫자는 그 항목을 import 하거나 경로로 부르는 **파일 수**다(테스트 포함, 주석 제외). AIVoca 는 비공개 저장소라 사용 여부만 O 로 적는다.
- `wasm` 열은 같은 저장소의 `aileno-wasm` 크레이트다.
- AINoto·AIVoca 는 빌드하지 않고 소스 검색으로만 확인했다. 축소 뒤 실제로 깨지는 지점은 5단계에서 다시 확인한다.
- crates.io 로 받은 다른 사용자의 사용 여부는 알 수 없다. 그래서 앱용 문서에 있는 항목은 축소로 단정하지 않고 "결정 필요"로 뺐다.

## 전체 목록

### `assets`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `configure_jinja_loader` | fn | - | - | - | - | - | 축소 | 코어 라우터 조립에서만 씀 |
| `serve_public` | fn | - | - | - | - | - | 축소 | 코어 라우터 조립에서만 씀 |

### `cache`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `CacheError` | struct | - | - | - | - | - | 유지 | `cache::Cache.forget` 시그니처에 노출 |
| `CacheStore` | trait | - | - | - | - | - | 결정 필요 | D2 |
| `MemoryCache` | struct | - | - | - | - | - | 축소 | `Cache::memory`·`Cache::from_config` 로 충분, 구현 타입 노출 불필요 |
| `RedisCache` | struct | - | - | - | - | - | 축소 | `Cache::memory`·`Cache::from_config` 로 충분, 구현 타입 노출 불필요 |
| `Cache` | struct | - | - | - | 5 | O | 유지 | 직접 사용 |

### `cli`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `Cli` | struct | - | - | - | - | - | 축소 | 앱은 `handle_cli` 만 부름 |
| `Commands` | enum | - | - | - | - | - | 축소 | 앱은 `handle_cli` 만 부름 |
| `handle_cli` | fn | 1 | - | - | 1 | O | 유지 | 직접 사용 |

### `config`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `env` | fn | 1 | - | - | 4 | - | 유지 | 직접 사용 |
| `env_bool` | fn | - | - | - | - | - | 결정 필요 | D5 |
| `env_num` | fn | - | - | - | 1 | - | 유지 | 직접 사용 |
| `SessionDriver` | enum | - | - | - | - | - | 유지 | `config::AppConfig.session_driver` 시그니처에 노출 |
| `CacheDriver` | enum | 1 | - | - | - | O | 유지 | 직접 사용 |
| `AppConfig` | struct | 2 | - | 1 | 12 | O | 유지 | 직접 사용 |

### `core`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `AppError` | enum | 1 | 4 | - | 36 | O | 유지 | 직접 사용 |
| `AppResult` | type | 2 | 3 | 1 | 46 | O | 유지 | 직접 사용 |
| `AppSession` | struct | 1 | 2 | 1 | 8 | O | 유지 | 직접 사용 |
| `AppState` | struct | - | 1 | - | 7 | O | 유지 | 직접 사용 |
| `Ctx` | struct | 2 | 3 | 1 | 53 | O | 유지 | 직접 사용 |
| `BoxedFilter` | type | - | - | - | 7 | O | 유지 | 직접 사용 |
| `Filter` | trait | 2 | 2 | 1 | 11 | O | 유지 | 직접 사용 |
| `RouteInfo` | struct | - | - | - | - | - | 유지 | `App.route_list` 시그니처에 노출 |
| `WsLimits` | struct | - | - | - | - | O | 유지 | 직접 사용 |
| `App` | struct | 2 | - | 1 | 4 | O | 유지 | 직접 사용 |

### `cors`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `build_cors_layer` | fn | - | - | - | - | - | 축소 | `AppConfig` 의 cors 필드로 켬, 직접 호출 없음 |
| `parse_origins` | fn | - | - | - | - | - | 축소 | `AppConfig` 의 cors 필드로 켬, 직접 호출 없음 |

### `csrf`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `CSRF_SESSION_KEY` | const | - | - | - | - | O | 유지 | 직접 사용 |
| `CSRF_FIELD_NAME` | const | - | - | - | - | - | 축소 | 템플릿 `csrf_field()` 와 `CsrfFilter` 가 대신함 |
| `CSRF_HEADER_NAME` | const | - | - | - | - | - | 축소 | 템플릿 `csrf_field()` 와 `CsrfFilter` 가 대신함 |
| `CsrfPending` | struct | - | - | - | - | - | 축소 | 템플릿 `csrf_field()` 와 `CsrfFilter` 가 대신함 |
| `get_or_create_csrf_token` | fn | - | - | - | - | - | 축소 | 템플릿 `csrf_field()` 와 `CsrfFilter` 가 대신함 |
| `CsrfFilter` | struct | 1 | - | - | 1 | O | 유지 | 직접 사용 |

### `db`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `Db` | type | - | - | 1 | 12 | O | 유지 | 직접 사용 |
| `DbPool` | type | 1 | 2 | - | 97 | O | 유지 | 직접 사용 |
| `DbRow` | type | - | - | - | - | - | 유지 | `dialect::query_as` 시그니처에 노출 |
| `connect` | fn | - | - | - | 2 | - | 유지 | 직접 사용 |
| `rollback_latest` | fn | - | - | - | - | - | 축소 | `cargo spark migrate:rollback` 구현용 |
| `Model` | trait | 1 | 5 | - | 53 | - | 유지 | 직접 사용 |
| `ModelBuilder` | struct | - | - | - | - | - | 유지 | `db::Model.query` 시그니처에 노출 |
| `Pager` | struct | - | - | - | - | - | 유지 | `db::ModelBuilder.paginate` 시그니처에 노출 |

### `db_value`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `DbValue` | enum | - | - | - | 3 | - | 유지 | 직접 사용 |

### `dialect`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `EPOCH_NOW` | const | - | - | - | - | - | 결정 필요 | D4 |
| `URL_SCHEMES` | const | - | - | - | 1 | - | 유지 | 직접 사용 |
| `dummy_url` | fn | - | - | 1 | - | - | 유지 | 직접 사용 |
| `check_url_scheme` | fn | - | - | - | - | - | 축소 | `db::connect`·작업 큐 내부용 |
| `sql` | fn | - | - | - | 1 | - | 유지 | 직접 사용 |
| `quote_ident` | fn | - | - | - | - | - | 결정 필요 | D5 |
| `eq_ci` | fn | - | - | - | 10 | - | 유지 | 직접 사용 |
| `UTC_NOW` | const | - | - | - | 16 | O | 유지 | 직접 사용 |
| `interval` | fn | - | - | - | - | - | 결정 필요 | D4 |
| `utc_ago` | fn | - | - | - | 13 | - | 유지 | 직접 사용 |
| `utc_after` | fn | - | - | - | 7 | - | 유지 | 직접 사용 |
| `SIGNED` | const | - | - | - | 5 | - | 유지 | 직접 사용 |
| `SKIP_LOCKED` | const | - | - | - | - | - | 축소 | `db::connect`·작업 큐 내부용 |
| `begin_write` | fn | - | - | - | 13 | - | 유지 | 직접 사용 |
| `insert_ignore` | fn | - | - | - | 12 | O | 유지 | 직접 사용 |
| `query` | fn | - | - | - | 79 | O | 유지 | 직접 사용 |
| `query_as` | fn | - | - | - | 62 | O | 유지 | 직접 사용 |
| `query_scalar` | fn | - | - | - | 78 | O | 유지 | 직접 사용 |
| `InsertId` | struct | - | - | - | - | - | 유지 | `dialect::insert_id` 시그니처에 노출 |
| `insert_id` | fn | - | - | - | 40 | O | 유지 | 직접 사용 |

### `force_https`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `HttpsDecision` | enum | - | - | - | - | - | 축소 | `AppConfig` 필드로 켬, 직접 호출 없음 |
| `decide` | fn | - | - | - | - | - | 축소 | `AppConfig` 필드로 켬, 직접 호출 없음 |
| `parse_hosts` | fn | - | - | - | - | - | 축소 | `AppConfig` 필드로 켬, 직접 호출 없음 |
| `validate_hosts` | fn | - | - | - | - | - | 축소 | `AppConfig` 필드로 켬, 직접 호출 없음 |
| `force_https` | fn | - | - | - | - | - | 축소 | `AppConfig` 필드로 켬, 직접 호출 없음 |

### `helpers`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `number` | mod | - | - | - | - | - | 결정 필요 | D5 |

### `helpers::number`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `size_label` | fn | - | - | - | - | - | 결정 필요 | D5 |

### `jwt`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `Claims` | struct | - | - | - | - | - | 결정 필요 | D1 |
| `create_jwt` | fn | - | - | - | - | - | 결정 필요 | D1 |
| `verify_jwt` | fn | - | - | - | - | - | 축소 | `JwtAuthFilter` 내부용, 문서에 없음 |
| `revoke_jwt` | fn | - | - | - | - | - | 결정 필요 | D1 |
| `is_jwt_revoked` | fn | - | - | - | - | - | 축소 | `JwtAuthFilter` 내부용, 문서에 없음 |
| `JwtAuthFilter` | struct | - | - | - | - | - | 결정 필요 | D1 |

### `observability`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `REQUEST_ID_HEADER` | const | - | - | - | - | - | 축소 | 프레임워크가 자동 등록, 앱은 `init_logging` 만 부름 |
| `RequestId` | struct | - | - | - | - | - | 축소 | 프레임워크가 자동 등록, 앱은 `init_logging` 만 부름 |
| `LogFormat` | enum | - | - | - | - | - | 축소 | 프레임워크가 자동 등록, 앱은 `init_logging` 만 부름 |
| `init_logging` | fn | 1 | - | - | 1 | O | 유지 | 직접 사용 |
| `UNMATCHED_PATH` | const | - | - | - | - | - | 축소 | 프레임워크가 자동 등록, 앱은 `init_logging` 만 부름 |
| `log_path` | fn | - | - | - | - | - | 축소 | 프레임워크가 자동 등록, 앱은 `init_logging` 만 부름 |
| `request_log` | fn | - | - | - | - | - | 축소 | 프레임워크가 자동 등록, 앱은 `init_logging` 만 부름 |
| `healthz` | fn | - | - | - | - | - | 축소 | 프레임워크가 자동 등록, 앱은 `init_logging` 만 부름 |
| `readyz` | fn | - | - | - | - | - | 축소 | 프레임워크가 자동 등록, 앱은 `init_logging` 만 부름 |

### `prelude`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `App` | 재노출 | - | - | - | - | - | 결정 필요 | D6 |
| `AppError` | 재노출 | - | - | - | - | - | 결정 필요 | D6 |
| `AppResult` | 재노출 | - | - | - | - | - | 결정 필요 | D6 |
| `Ctx` | 재노출 | - | - | - | - | - | 결정 필요 | D6 |
| `Model` | 재노출 | - | - | - | - | - | 결정 필요 | D6 |

### `rate_limit`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `client_ip` | fn | - | - | 1 | 3 | O | 유지 | 직접 사용 |
| `too_many_requests` | fn | - | - | - | - | O | 유지 | 직접 사용 |
| `RateLimitFilter` | struct | 1 | - | - | 1 | O | 유지 | 직접 사용 |
| `LoginThrottle` | struct | - | 1 | - | 3 | O | 유지 | 직접 사용 |

### `realtime`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `RealtimeMessage` | struct | - | - | - | - | - | 유지 | `realtime::RealtimeHub.subscribe` 시그니처에 노출 |
| `RealtimeHub` | struct | - | - | - | 1 | - | 유지 | 직접 사용 |

### `resources`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `SeederFn` | type | - | - | - | - | - | 유지 | `resources::Resources.seeder` 시그니처에 노출 |
| `Resources` | struct | 1 | - | - | 1 | O | 유지 | 직접 사용 |
| `register` | fn | 1 | - | - | 1 | O | 유지 | 직접 사용 |
| `migrator` | fn | - | - | - | - | O | 유지 | 직접 사용 |

### `security_headers`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `SecurityHeadersSettings` | struct | - | - | - | - | - | 축소 | `AppConfig` 필드로 켬, 직접 호출 없음 |
| `SecurityHeaders` | struct | - | - | - | - | - | 축소 | `AppConfig` 필드로 켬, 직접 호출 없음 |

### `session_file`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `FileSessionStore` | struct | - | - | - | - | - | 축소 | `SESSION_DRIVER` 로 고름, 직접 생성 없음 |

### `session_redis`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `RedisSessionStore` | struct | - | - | - | - | - | 축소 | `SESSION_DRIVER` 로 고름. 4단계에서 `redis` feature 뒤로 옮겼다 |

### `session_store`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `DbSessionStore` | struct | - | - | - | - | - | 축소 | `SESSION_DRIVER` 로 고름, 직접 생성 없음 |

### `theme`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `ThemeOverlay` | struct | - | - | - | 1 | - | 유지 | 직접 사용 |
| `set_overlay` | fn | - | - | - | 4 | - | 유지 | 직접 사용 |
| `generation` | fn | - | - | - | - | - | 결정 필요 | D3 |
| `asset_base` | fn | - | - | - | - | - | 결정 필요 | D3 |
| `is_active` | fn | - | - | - | - | - | 결정 필요 | D3 |
| `asset_rev` | fn | - | - | - | - | - | 결정 필요 | D3 |
| `overlay_source` | fn | - | - | - | - | - | 결정 필요 | D3 |

### `upload`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `UploadedFile` | struct | - | - | - | 3 | O | 유지 | 직접 사용 |

### `validation`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `Locale` | enum | - | - | - | - | - | 결정 필요 | D7 |
| `RuleFn` | type | - | - | - | - | - | 결정 필요 | D7 |
| `Validator` | struct | - | - | - | - | - | 결정 필요 | D7 |

### `view_globals`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `set` | fn | - | - | - | 4 | - | 유지 | 직접 사용 |
| `remove` | fn | - | - | - | 3 | - | 유지 | 직접 사용 |
| `all` | fn | - | - | - | 1 | - | 유지 | 직접 사용 |

### `worker`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `ensure_tables` | fn | - | - | - | - | - | 축소 | `App::run`·`Scheduler` 내부용 |
| `Job` | trait | - | 1 | - | 5 | - | 유지 | 직접 사용 |
| `JobQueue` | struct | - | - | - | 1 | - | 유지 | 직접 사용 |
| `spawn_worker` | fn | - | - | - | - | - | 축소 | `App::run`·`Scheduler` 내부용 |
| `acquire_cron_lock` | fn | - | - | - | - | - | 축소 | `App::run`·`Scheduler` 내부용 |
| `Scheduler` | struct | - | - | - | 1 | O | 유지 | 직접 사용 |

### `testing`

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `TestDb` | struct | 1 | - | - | - | - | 유지 | 직접 사용 |
| `test_db` | fn | 1 | - | - | - | - | 유지 | 직접 사용 |
| `TestResponse` | struct | - | - | - | - | - | 유지 | `testing::TestClient.get` 시그니처에 노출 |
| `FilePart` | struct | - | - | - | - | - | 유지 | `testing::TestClient.post_multipart` 시그니처에 노출 |
| `TestClient` | struct | 1 | - | - | - | - | 유지 | 직접 사용 |

### 크레이트 루트

| 항목 | 종류 | 기준 앱 | stubs | wasm | AINoto | AIVoca | 제안 | 근거 |
|---|---|---|---|---|---|---|---|---|
| `argon2` | 재노출 | - | 1 | - | - | - | 유지 | 직접 사용 |
| `async_trait` | 재노출 | - | 2 | - | - | - | 유지 | 직접 사용 |
| `axum` | 재노출 | - | 3 | - | - | - | 유지 | 직접 사용 |
