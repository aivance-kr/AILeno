# Model과 쿼리 빌더

(`crates/aileno/src/db.rs`) 모델은 `Serialize` + `sqlx::FromRow`를 derive하고 `Model`을 구현합니다.

```rust
use crate::framework::db::Model; // find/insert/query 등을 쓰는 파일에 필수

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Post {
    pub id: i64,
    pub title: String,
    pub content: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

impl Model for Post {
    const TABLE: &'static str = "posts";
}
```

- `TIMESTAMP` 컬럼은 `chrono::DateTime<chrono::Utc>`로 매핑합니다(`NaiveDateTime` 금지).
- 비밀번호 해시 필드엔 `#[serde(skip_serializing)]`.
- 기본 PK 컬럼은 `id`(`PRIMARY_KEY` 상수로 변경 가능).

## CRUD

```rust
let post = Post::find(&ctx.db, id).await?;                       // Option<Post>
let all = Post::all(&ctx.db).await?;
let new_id = Post::insert(&ctx.db, &[("title", &title), ("content", &content)]).await?;
Post::update(&ctx.db, id, &[("title", &title)]).await?;          // bool
Post::delete(&ctx.db, id).await?;                                // bool
```

`insert`/`update`의 값 슬라이스는 **모두 같은 타입**이어야 합니다(`&String`끼리 또는 `&str`끼리).

## 체이닝 쿼리

```rust
let list = Post::query()
    .where_eq("status", "published")
    .where_like("title", "%공지%")
    .order_by("id", "DESC")
    .limit(10)
    .get(&ctx.db)
    .await?;
```

| 조건 | `where_eq` `where_ne` `where_gt` `where_lt` `where_like` |
|------|------|
| 정렬·범위 | `order_by(col, "ASC"\|"DESC")`, `limit(n)`, `offset(n)` |
| 종결 | `get`, `first`, `count`, `paginate(&ctx, per_page)` |

값은 바인딩되고 컬럼명·정렬 방향은 식별자 검증을 거칩니다. **사용자 입력을 식별자로 넘기지 마세요.**

## 페이지네이션

```rust
let (posts, pager) = Post::query().order_by("id", "DESC").paginate(&ctx, 10).await?;
ctx.view("posts/index.html", minijinja::context! { posts, pager })
```

URL의 `?page=N`을 자동 인식하며 템플릿에서 `{{ pager.links() | safe }}`로 네비게이션을 그립니다. `Pager`는 `current_page`, `per_page`, `total_items`, `total_pages`를 가집니다.

> 한 바이너리는 하나의 DB(MySQL·MariaDB, PostgreSQL, SQLite 중 하나)만 씁니다. 직접 쓰는 SQL 은 `?` 자리표시자를 쓰고 `dialect::query(..)`(또는 `query_as`·`query_scalar`) 를 거치며(sqlx 0.9 부터 문자열 리터럴만 바로 받고, 동적으로 조립한 SQL 은 상수·검증된 식별자만 끼워 넣었는지 확인한 뒤 `sqlx::AssertSqlSafe(..)` 로 감쌉니다. 값은 항상 `.bind()`), 대소문자 무시 비교는 `where_eq_ci` 를 씁니다(SQLite 는 ASCII 영문자만).
>
> 며칠 전·후 같은 시각 조건은 `dialect::utc_ago("?", "DAY")`·`utc_after(..)` 로 씁니다. SQLite 는 시각을 문자열로 비교하므로 직접 쓰는 SQL 에 `DateTime<Utc>` 를 바인딩할 때 `.naive_utc()` 를 붙이고(`where_gt` 등 빌더는 자동 변환), 읽은 값으로 쓰는 트랜잭션은 `db.begin()` 대신 `dialect::begin_write(&ctx.db)` 로 시작합니다.
