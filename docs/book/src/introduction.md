# AILeno

AILeno는 **CodeIgniter 4의 생산성과 직관적인 문법**을 Rust(Axum + SQLx + MiniJinja)로 옮긴 경량 풀스택 웹 프레임워크입니다.
AI 코딩 도구가 안전하고 일관되게 코드를 쓰도록 "좁은 길"을 깔아주는 것이 목표입니다.

## 이 문서의 구성

| 영역 | 내용 |
|------|------|
| [시작하기](guide/getting-started.md) | 설치, DB 준비, 첫 실행 |
| [API 레퍼런스](reference/ctx.md) | `Ctx`, `Model`, 검증, 필터, 세션, 캐시, 큐·크론, JWT, 실시간, 설정 |
| [게시판 튜토리얼](tutorial/board.md) | 첫 CRUD를 1시간 안에 완성 |
| [배포 가이드](deploy/deployment.md) | 릴리즈 빌드, 환경변수, 프록시, 다중 인스턴스 |

## 원칙

- 컨트롤러 액션은 `ctx: Ctx` 하나만 받고 `AppResult`를 반환합니다.
- 새 파일은 `cargo spark make:*` 생성기로 만듭니다.
- 값은 항상 `Model`/빌더의 바인딩 API로 DB에 전달합니다.
- 모든 `<form method="POST">`에는 `{{ csrf_field() | safe }}`를 넣습니다.

> 이 문서의 예제와 설정 키는 `cargo test`(`docs_check`) 및 CI의 `mdbook build`와 `.env.example`로 코드와의 일치를 검증합니다.
> 규칙의 원본(AI 코딩 지침서)은 저장소의 [`CLAUDE.md`](https://github.com/aivance-kr/AILeno/blob/main/CLAUDE.md)입니다.
