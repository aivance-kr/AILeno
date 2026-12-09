# CI4 게시판과 성능 비교

CodeIgniter 4로 만든 헤드리스 게시판(ci4-board)의 읽기 API 5개를 aileno로 옮기고, 같은 DB 복사본을 읽게 해 처리량과 지연을 비교했습니다. 이식은 [`board_api.rs`](https://github.com/aivance-kr/AILeno/blob/dev/apps/ainoto/src/app/controllers/board_api.rs), 측정은 `scripts/bench-ci4.sh`입니다.

## 결과 요약

동시 접속 32, 5,000건씩 3회 측정한 중앙값입니다. 오류(2xx 아님)는 모든 줄에서 0건이었습니다.

| 엔드포인트 | CI4 req/s | aileno req/s | 배수 | CI4 p95(ms) | aileno p95(ms) |
|---|---:|---:|---:|---:|---:|
| `boards` | 981 | 2,363 | 2.4x | 67 | 19 |
| `boards/free` | 1,482 | 6,201 | 4.2x | 30 | 7 |
| `boards/free/articles?per_page=15` | 146 | 2,786 | 19.1x | 336 | 16 |
| `boards/free/articles?per_page=15&page=50` | 179 | 829 | 4.6x | 197 | 43 |
| `boards/free/articles?keyword=ci` | 446 | 485 | 1.1x | 81 | 83 |
| `boards/free/articles/26404` (조회수 +1 쓰기 포함) | 1,498 | 2,574 | 1.7x | 26 | 13 |
| `boards/free/articles/26404/comments` | 1,846 | 4,350 | 2.4x | 21 | 7 |

- 읽기 위주의 단순 조회는 1.7~4배, 목록(조인 + 카운트)은 최대 19배 차이가 났습니다.
- `LIKE '%키워드%'` 검색은 인덱스를 타지 못해 DB가 병목이므로 거의 차이가 없습니다. 언어를 바꿔도 풀리지 않는 구간입니다.
- DB 쿼리 시간이 지배적인 엔드포인트일수록 배수가 줄어듭니다.

## 측정 환경과 조건

- Apple M2 Pro(10코어), macOS, 로컬 MySQL, 도구 `ab`(ApacheBench), 두 서버와 부하 도구가 같은 머신입니다.
- 데이터: 게시글 26,058건, 댓글 55,554건, 회원 6,781명(원본 DB를 `codeigniter_bench`로 복사).
- aileno(`apps/ainoto`): `cargo build --release -p ainoto`, 포트 13051, `RATE_LIMIT_ENABLED=false`.
- CI4: PHP 8.5 내장 서버(`PHP_CLI_SERVER_WORKERS=8`) + opcache, `CI_ENVIRONMENT=production`, 속도 제한 필터는 캐시 핸들러를 `dummy`로 두어 무력화(저장소 수정 없음).
- 키프얼라이브 없이(`ab -k` 미사용) 양쪽 같은 조건으로 요청했습니다. 요청 전 300건 워밍업.

## 비교할 때 주의할 점

- php-fpm + nginx 구성이 아니라 PHP 내장 서버입니다. 운영 구성의 CI4는 결과가 더 좋을 수 있습니다.
- 응답 형태는 `{success, data, message|meta}`로 맞췄지만 값 타입이 다릅니다. CI4는 숫자를 문자열(`"26404"`)로, aileno는 숫자로 내보냅니다.
- 이식 과정에서 보안 검토를 반영해 aileno 응답에서 작성 IP, 로그인 ID(`user_id`), 등록 단말 필드를 뺐고, 비밀글·삭제/미사용 게시판은 비회원에게 열지 않습니다. 페이로드가 CI4보다 약간 작습니다.
- 목록의 총 건수(`COUNT`)는 조인 없이 셉니다(결과는 같음).
- 쓰기 API와 JWT 인증은 아직 옮기지 않았으므로 이 표에 없습니다.

## 다시 측정하기

1. 원본 DB를 복사합니다(`mysqldump --set-gtid-purged=OFF` 후 `codeigniter_bench`에 적재).
2. `apps/ainoto/.env`에 `DATABASE_URL`(복사본), `APP_PORT=13051`, `RATE_LIMIT_ENABLED=false`를 두고 `cargo build --release -p ainoto` 후 `apps/ainoto`에서 `../../target/release/ainoto serve`.
3. ci4-board 디렉터리에서 CI4를 띄웁니다.
   ```bash
   env PHP_CLI_SERVER_WORKERS=8 CI_ENVIRONMENT=production \
     'database.default.database=codeigniter_bench' 'cache.handler=dummy' \
     php -d opcache.enable_cli=1 -S 127.0.0.1:13052 -t public \
     vendor/codeigniter4/framework/system/rewrite.php
   ```
4. `scripts/bench-ci4.sh 5000 32 3`을 실행합니다(요청 수, 동시성, 반복).
