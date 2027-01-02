# AILeno 로드맵 — 0.4.0에서 1.0.0까지

작성: 2026-12-30. 기준 버전 0.3.1 (2026-12-22), main에 미릴리즈 2건
(`App::ws_with_ctx`, 테스트 임시 DB 삭제 수정).

진행 상황은 이슈 [#353](https://github.com/aivance-kr/AILeno/issues/353)에서 추적한다.

## 원칙

- **1.0은 기능 개수가 아니라 약속이다.** "breaking 변경은 major에서만
  한다"는 선언이므로, 로드맵은 기능을 쌓는 계획이 아니라 그 약속을
  지킬 수 있는 상태까지 가는 단계다.
- **날짜가 아니라 게이트로 끊는다.** 각 버전은 아래 완료 기준을
  충족했을 때 낸다. 일정 압박으로 게이트를 건너뛰지 않는다.
- **버전 정책** (CHANGELOG 기존 정책 유지): 0.x 동안 breaking은
  minor, 호환 수정은 patch. 1.0 이후 SemVer.
- **1.0 게이트에 외부 사용자를 필수로 넣지 않는다.** AINoto
  도그푸딩으로 판단한다. 외부 피드백이 들어오면 0.8·0.9에 반영하되,
  1.0 시점이 통제 밖으로 나가지 않게 한다.
- 새 기능 표면을 넓히는 항목은 이 로드맵에 없다. 아래 "1.0 이후"
  목록 참조.

## 0.4.0 — 첫날 마찰 제거

이슈: [#345](https://github.com/aivance-kr/AILeno/issues/345)

목표: 남이 써볼 수 있는 상태.

- SQLite 백엔드 feature (기본값은 mysql 유지)
- 공개 테스트 키트 (`testing` feature: TestDb·TestClient)
- 의존성 재노출 + prelude (breaking)
- 무중단 종료가 큐·크론 작업을 기다림
- AppConfig 리터럴 깨짐 방지 (breaking)

완료 기준: 빈 프로젝트 절차를 README 그대로 밟아 새 앱이 뜨고,
DB 서버 없이(SQLite) 회원가입→로그인→글쓰기가 동작한다.

## 0.5.0 — API 표면 동결 후보

이슈: [#354](https://github.com/aivance-kr/AILeno/issues/354)

목표: 1.0 이후 줄일 수 없는 공개 표면을 지금 정리한다.
현재 `pub mod` 25개. CHANGELOG 정책상 사용처가 적은 모듈
(assets, cors, force_https, jwt, security_headers, session_file,
session_redis, session_store, validation)은 minor에서 축소가
가능하다고 이미 선언돼 있다. 선언을 실행으로 옮기는 버전이다.

- 모듈별 공개 항목 감사: 앱이 직접 쓰는 것만 pub, 나머지는
  pub(crate) 또는 비공개. 감사 결과를 문서로 남긴다.
- 에러 타입 일원화: 핸들러·모델·검증 오류가 한 타입 체계로
  수렴하는지 확인하고, 갈라져 있으면 합친다.
- 주요 enum/struct에 `#[non_exhaustive]` 적용 (변형·필드 추가가
  breaking이 되지 않게).
- 항상 끌려오는 의존성을 feature 뒤로: redis는 세션·캐시·rate
  limit 드라이버를 쓸 때만 필요하므로 선택 의존성으로 분리한다.
  그 외 의존성도 같은 기준으로 점검한다.
- CI에 `cargo-semver-checks` 도입: breaking 변경을 기계가 잡고,
  의도한 breaking은 PR에서 명시적으로 승인한다.

완료 기준: 공개 API 목록이 문서화돼 있고, semver-checks가 CI
게이트로 돌며, 기본 feature 빌드에 redis가 포함되지 않는다.

## 0.6.0 — 실전 검증과 업그레이드 경로

이슈: [#355](https://github.com/aivance-kr/AILeno/issues/355)

목표: minor 업그레이드가 실제로 얼마나 아픈지 측정하고, 아픔을
예측 가능하게 만든다.

- AINoto를 최신 0.x로 올려 마이그레이션 비용(수정
  파일 수, 소요 시간)을 기록한다.
- minor마다 업그레이드 가이드 문서화: 이전 버전에서 뭘 바꿔야
  하는지, 자동 치환 가능한 항목은 명령어까지.
- deprecation 규칙 확정: 공개 항목 제거는 최소 한 minor 전에
  `#[deprecated]`로 예고한 뒤에만 한다.
- MSRV 정책 명문화: 현재 Rust 1.94. MSRV 인상은 minor에서만,
  인상 시 CHANGELOG에 명시한다.

완료 기준: AINoto가 최신 0.x에서 운영되고, 업그레이드
가이드와 deprecation·MSRV 정책이 문서에 있다.

## 0.7.0 — 배포와 문서 완성

이슈: [#356](https://github.com/aivance-kr/AILeno/issues/356)

목표: 시작 절차와 문서가 썩지 않는 구조를 만든다.

- axum 0.7을 0.8로 올린다. `aileno`가 `axum`을 재노출하고 `Filter`
  시그니처에도 axum 타입이 있어서, 1.0 이후에 올리면 major가 필요하다.
  - 템플릿·예제·문서보다 먼저 한다. 0.8은 경로 문법이 `/:id`에서
    `/{id}`로, `/*path`에서 `/{*path}`로 바뀌어 라우트 예제가 모두
    영향을 받는다.
  - 앱 라우트를 새 문법으로 바꾸게 할지, 프레임워크가 기존 문법을
    변환해 줄지 착수할 때 정한다.
  - axum 버전에 묶인 `tower-sessions`도 함께 올리고, `tower-http`도
    이때 최신으로 맞춘다.
  - 업그레이드 가이드에 앱이 바꿔야 할 항목을 적는다.
- `cargo generate` 템플릿 또는 `spark new`로 빈 프로젝트
  9단계 수동 절차를 제거한다.
- `examples/`를 저장소에 두고 CI에서 컴파일 검증한다. 문서
  예제 코드도 같은 방식으로 검증한다 (doctest 또는 추출 검사).
- book(mdBook)이 전 모듈을 커버하는지 점검하고 빈 곳을 채운다.
- docs.rs feature 메타데이터 정리: feature별 문서 표시.
- CI4 성능 비교를 재현 가능한 스크립트로 만든다. 측정 기록이
  아니라 남이 같은 조건으로 다시 돌릴 수 있는 형태여야 한다.

완료 기준: 명령 한 번으로 새 앱이 생성돼 실행되고, 예제·문서
코드가 CI에서 검증되며, 벤치마크 재현 절차가 문서에 있다.
axum 0.8 기반으로 AINoto가 빌드되고 테스트를 통과한다.

## 0.8.0 — 보안·운영 하드닝

이슈: [#357](https://github.com/aivance-kr/AILeno/issues/357)

목표: 1.0 약속에 보안·운영 신뢰를 포함시킨다.

- `cargo audit`/`cargo deny`를 CI 게이트로. 예외는 사유와
  만료일을 적어 관리한다. (완료, 2027-01-02)
  - `cargo audit` PR 게이트와 예외 만료일 검사 (완료, 2027-01-02)
  - `cargo deny` 라이선스·출처·`*` 버전 검사 (완료, 2027-01-02)
- SECURITY.md와 취약점 제보 경로 공개. (완료, 2027-01-01)
- validation·업로드·라우터 파싱에 퍼징 또는 프로퍼티 테스트.
  업로드 내용 검사(0.3.0)는 우회 케이스를 테스트로 고정한다.
- 장시간 부하·soak 테스트: 큐·크론·세션·SSE/WebSocket 연결의
  누수와 자원 고갈을 확인한다.
- HTTP 타임아웃 추가: 요청 처리 시간 제한을 환경 변수로
  설정하게 하고, 헤더·본문을 아주 느리게 보내는 연결(slowloris)을
  끊는다. SSE·WebSocket과 대용량 전송은 예외를 정한다. (완료, 2027-01-02)
- DB 풀 설정 확대: 전에는 `DB_MAX_CONNECTIONS`만 설정할 수 있었다.
  연결 획득 대기, 유휴 유지, 최대 수명, 최소 연결 수를 환경
  변수로 열고, 풀이 고갈됐을 때의 응답과 로그를 테스트로 고정한다.
  (완료, 2027-01-02)
- 메트릭(Prometheus 등) 제공 여부 결정. 넣든 안 넣든 1.0 전에
  결정하고 문서화한다. 넣으면 공개 표면에 포함되므로 0.5의
  감사 기준을 적용한다.
- `chrono` 유지 여부 결정. 2026-09-14에 유지보수 중단으로
  공지됐다(RUSTSEC-2026-0543, 취약점은 아니고 수정 버전 없음).
  sqlx와 `cron`도 쓰고 있어 직접 의존만 빼서는 사라지지 않는다.
  공개 타입(DB 값)과 `make:resource` 생성 모델에도 쓰여 교체하면
  breaking이다. 유지할지 교체할지 1.0 전에 정하고 근거를 문서화한다.

완료 기준: 보안 게이트가 CI에서 돌고, 제보 경로가 공개돼 있으며,
soak 테스트 결과가 기록돼 있다.

## 0.9.0 — 동결 (RC 성격)

이슈: [#358](https://github.com/aivance-kr/AILeno/issues/358)

목표: 1.0과 코드가 같은 버전을 먼저 운영해 본다.

- API 동결. 버그 수정과 문서만 허용한다. breaking이 꼭
  필요해지면 0.9를 버리고 0.10으로 간다 (동결 실패를 인정하는
  절차를 미리 정해 둔다).
- AINoto 운영을 0.9로 최소 4주 돌린다. 그 기간 breaking이
  필요한 상황이 나오지 않는 것이 게이트다.
- 0.9→1.0 업그레이드 가이드는 "변경 없음"이어야 한다.

완료 기준: 4주 운영 동안 breaking 요구 0건, semver-checks 기준
0.9와 1.0 후보의 API 무변경.

## 1.0.0 — 게이트 체크리스트

이슈: [#359](https://github.com/aivance-kr/AILeno/issues/359)

전부 충족했을 때만 낸다.

- [ ] 0.9 대비 API 무변경 (semver-checks 통과)
- [ ] AINoto 0.9 운영 4주, breaking 요구 0건
- [ ] 업그레이드 가이드·MSRV 정책·deprecation 규칙 문서화
- [ ] 지원 정책 명문화: 패치 백포트를 어디까지 하는지
      (예: 최신 minor만, 또는 1.x 전체 보안 패치)
- [x] SECURITY.md와 제보 경로 공개
- [ ] CHANGELOG에 1.0 약속 명시: breaking은 major에서만

## 1.0 이후로 미루는 것

아래는 수요 신호가 생기기 전에는 만들지 않는다. 만들게 되면
1.x minor로 추가한다 (breaking 없이 가능한 항목들이다).

- OpenAPI 생성
- 메일 발송, S3 등 외부 스토리지
- i18n
- 런타임 다중 DB (한 바이너리에서 백엔드 동시 사용)

## 별도 결정 사항

- **aileno-wasm / ainex-core 공개 여부**: 플러그인 API 안정성까지
  프레임워크 1.0에 묶으면 게이트가 무거워진다. 프레임워크 1.0과
  분리해 따로 결정한다.
- **기본 백엔드 전환** (mysql → sqlite): 0.4에서는 바꾸지 않는다.
  전환하려면 별도 minor에서 breaking으로 다룬다.
- **AINoto의 aileno 버전 추종 속도**: 각 minor 릴리즈 후 올릴지,
  0.9까지 기다릴지는 운영 사정에 따라 정한다. 단 0.6과 0.9
  게이트에서는 최신 추종이 전제다.
