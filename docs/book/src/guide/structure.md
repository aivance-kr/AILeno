# 프로젝트 구조와 spark CLI

Cargo 워크스페이스입니다. 프레임워크(`crates/aileno`)와 그 위에서 만든 앱(`apps/*`)을 한 저장소에서 관리합니다.

```text
├── Cargo.toml               # 워크스페이스 (members: crates/aileno, apps/aileno, apps/ainoto)
├── docs/                    # PRD, TRD, 문서 사이트(book)
├── crates/aileno/           # 프레임워크 crate (수정 지양)
│   ├── src/                 # 코어 엔진 + spark CLI (cli.rs)
│   └── stubs/               # spark 생성기 템플릿
└── apps/<앱>/               # aileno(기준 앱), ainoto(게시판 엔진)
    ├── .env / .env.example  # 환경변수 (.env는 gitignore)
    ├── migrations/          # SQLx 마이그레이션 (릴리즈 빌드에 내장)
    ├── public/              # 정적 파일, uploads/
    ├── views/               # MiniJinja 템플릿 (layouts/base.html 상속)
    └── src/
        ├── main.rs          # 라우트·필터·크론 등록
        ├── resources.rs     # views·public·migrations 내장 → 프레임워크에 등록
        └── app/             # 비즈니스 로직 (controllers·models·filters·jobs·database/seeds)
```

`crates/aileno/`는 사용자 코드가 아닙니다. 기능이 부족하면 앱의 `src/app/`에서 해결하거나 먼저 논의하세요.
**앱 명령(`cargo spark ...`, `cargo run`)은 해당 앱 폴더(예: `apps/aileno`)에서 실행합니다.** `.env`, `views/`, `migrations/` 가 그 폴더 기준이기 때문입니다.
AINoto 는 AILeno 와 함께 관리하다가 둘 다 완성되어 공개할 시점에 `aivance-kr/AINoto` 저장소로 분리합니다.

## spark CLI

| 명령 | 설명 |
|------|------|
| `cargo spark serve [--watch]` | 개발 서버 |
| `cargo spark make:controller <이름>` | 컨트롤러 + `views/<이름>/index.html`, `mod.rs` 자동 등록 |
| `cargo spark make:resource <이름>` | CRUD 일괄: 모델·컨트롤러(7개 액션)·뷰 4개·마이그레이션, 라우트 코드 출력(index·show 공개, 쓰기는 `AuthFilter` 그룹. `make:auth` 필요, 수정·삭제는 작성자만). 기존 파일은 덮어쓰지 않음 |
| `cargo spark routes` | 등록된 라우트와 필터(실행 순서) 목록. DB 접속 불필요 |
| `cargo spark make:model <이름> [--table <테이블>]` | 모델 (테이블 기본값: 스네이크케이스 + `s`) |
| `cargo spark make:filter <이름>` | `<이름>Filter` 생성 |
| `cargo spark make:job <이름>` | `<이름>Job` 생성 |
| `cargo spark make:migration <이름>` | `migrations/<ts>_<이름>.up.sql/.down.sql` (`create_xxx`면 테이블 스텁) |
| `cargo spark make:seeder <이름>` / `db:seed <이름>` | 시더 생성 / 실행 |
| `cargo spark migrate` / `migrate:rollback` | 적용 / 최근 1건 롤백(.down.sql 필수) |
| `cargo spark make:auth` | 세션 로그인·회원가입·`AuthFilter`·users 마이그레이션 |

> 생성기는 `mod.rs`만 자동 등록합니다. **라우트는 앱의 `src/main.rs`의 `routes()`에 직접 등록**하세요(`cargo spark routes`도 이 함수를 읽습니다).
