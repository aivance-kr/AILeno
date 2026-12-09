# 운영 서버에서 게시판 성능 테스트

배포 디렉터리(`~/AILeno`)와 운영 DB를 건드리지 않고, 같은 서버에 벤치 전용 인스턴스(`~/AILeno-bench`, DB `aileno_bench`, 포트 `13041`)를 띄웁니다. 명령은 모두 배포 계정으로 위에서부터 실행합니다. `sudo`가 필요합니다.

> 같은 서버의 다른 서비스와 CPU·MySQL을 나눠 씁니다. 한가한 시간에, 낮은 동시 접속부터 시작합니다.

## 0. 준비 확인

[게시판 튜토리얼](../tutorial/board.md) 코드가 `~/AILeno`에 있다면 개발 서버를 `Ctrl+C`로 끄고 시작합니다. 컨트롤러가 읽는 두 화면이 있어야 합니다. 없으면 튜토리얼 5단계대로 만듭니다.

```bash
ls ~/AILeno/views/posts/index.html ~/AILeno/views/posts/show.html
```

포트가 비어 있는지 봅니다. 아무것도 출력되지 않아야 합니다.

```bash
ss -ltn | grep -w 13041
```

## 1. 벤치 디렉터리 만들기

```bash
cp -a ~/AILeno ~/AILeno-bench
```

## 2. 배포 디렉터리 원복

튜토리얼을 `~/AILeno`에서 실행했을 때만 필요합니다. [배포 디렉터리에서 개발 명령을 실행했다면](deployment.md#배포-디렉터리에서-개발-명령을-실행했다면)을 끝낸 뒤 돌아옵니다.

## 3. 벤치 DB와 설정

DB·계정을 만들고 벤치용 `.env`를 새로 씁니다(운영 `.env` 복사본을 덮어씁니다). 블록 전체를 한 번에 붙여 넣습니다.

```bash
cd ~/AILeno-bench && PW=$(openssl rand -hex 16) && sudo mysql <<SQL && cat > .env <<ENV && chmod 600 .env
CREATE DATABASE aileno_bench CHARACTER SET utf8mb4;
CREATE USER 'aileno_bench'@'localhost' IDENTIFIED BY '$PW';
CREATE USER 'aileno_bench'@'127.0.0.1' IDENTIFIED BY '$PW';
GRANT ALL ON aileno_bench.* TO 'aileno_bench'@'localhost';
GRANT ALL ON aileno_bench.* TO 'aileno_bench'@'127.0.0.1';
SQL
APP_ENV=production
APP_HOST=127.0.0.1
APP_PORT=13041
DATABASE_URL=mysql://aileno_bench:$PW@127.0.0.1:3306/aileno_bench
DB_MAX_CONNECTIONS=10
JWT_SECRET=$(openssl rand -hex 32)
SESSION_SECURE=false
RATE_LIMIT_ENABLED=false
LOG_LEVEL=warn
ENV
```

## 4. 빌드, 마이그레이션, 테스트 데이터

반드시 릴리즈 빌드로 측정합니다. `serve --watch`는 debug 빌드라 수치가 의미 없습니다.

```bash
cd ~/AILeno-bench && nice cargo build --release
```

```bash
cd ~/AILeno-bench && ./target/release/aileno migrate
```

글 1,000건을 넣습니다.

```bash
sudo mysql aileno_bench -e "SET SESSION cte_max_recursion_depth=1000; INSERT INTO posts (title, content) WITH RECURSIVE s(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM s WHERE n < 1000) SELECT CONCAT('bench ', n), REPEAT('content ', 50) FROM s;"
```

## 5. 실행과 부하

터미널 하나에서 서버를 띄웁니다.

```bash
cd ~/AILeno-bench && ./target/release/aileno serve
```

다른 터미널에서 먼저 응답이 `200`인지 확인합니다.

```bash
curl -s -o /dev/null -w '%{http_code}\n' http://127.0.0.1:13041/posts
```

기준선(DB 없음), 목록, 상세 순서로 잽니다.

```bash
ab -k -l -n 10000 -c 10 http://127.0.0.1:13041/healthz
```

```bash
ab -k -l -n 10000 -c 10 http://127.0.0.1:13041/posts
```

```bash
ab -k -l -n 10000 -c 10 http://127.0.0.1:13041/posts/500
```

`Requests per second`, `Failed requests`, `Non-2xx responses`, 백분위 지연을 기록합니다. `Non-2xx`가 있으면 그 수치는 버립니다. 이후 `-c`를 50, 100으로 올려 반복합니다.

결과 해석:

- `127.0.0.1` 직접 호출이라 WAF·Apache·네트워크는 빠진 앱 성능입니다.
- `ab`도 같은 서버의 CPU를 씁니다.
- DB 연결은 10개(`DB_MAX_CONNECTIONS`)입니다. 바꾸면 값을 함께 기록합니다.

## 6. 정리

서버를 `Ctrl+C`로 끈 뒤, 벤치 DB·계정·디렉터리를 삭제합니다. 되돌릴 수 없습니다.

```bash
sudo mysql -e "DROP DATABASE aileno_bench; DROP USER 'aileno_bench'@'localhost', 'aileno_bench'@'127.0.0.1';"
```

```bash
rm -rf ~/AILeno-bench
```
