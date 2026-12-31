//! DB 방언 차이를 한곳에 모은다. 손으로 쓰는 SQL 은 `?` 자리표시자로 쓰고 [`sql`] 을 거친다.

#[cfg(feature = "postgres")]
use sqlx::AssertSqlSafe;
use sqlx::{SqlSafeStr, SqlStr};
use std::borrow::Cow;

/// 현재 시각(유닉스 초, UTC) SQL 식.
#[cfg(feature = "mysql")]
pub(crate) const EPOCH_NOW: &str = "UNIX_TIMESTAMP()";
#[cfg(feature = "postgres")]
pub(crate) const EPOCH_NOW: &str = "(EXTRACT(EPOCH FROM now())::bigint)";
#[cfg(feature = "sqlite")]
pub(crate) const EPOCH_NOW: &str = "unixepoch()";

/// 이 빌드가 받는 `DATABASE_URL` 스킴. MariaDB 는 `mysql://` 또는 `mariadb://` 를 쓴다.
#[cfg(feature = "mysql")]
pub const URL_SCHEMES: &[&str] = &["mysql", "mariadb"];
#[cfg(feature = "postgres")]
pub const URL_SCHEMES: &[&str] = &["postgres", "postgresql"];
#[cfg(feature = "sqlite")]
pub const URL_SCHEMES: &[&str] = &["sqlite"];

/// 실제로 접속하지 않는 지연 풀용 더미 URL.
pub fn dummy_url(db_name: &str) -> String {
    format!("{}://localhost/{db_name}", URL_SCHEMES[0])
}

/// `DATABASE_URL` 스킴이 빌드한 DB 백엔드와 맞는지 확인한다. 어긋나면 사람이 알아볼 오류 문구를 돌려준다.
pub(crate) fn check_url_scheme(url: &str) -> Result<(), String> {
    let scheme = url.split("://").next().unwrap_or("");
    #[cfg(not(feature = "sqlite"))]
    let ok = url.contains("://") && URL_SCHEMES.contains(&scheme.to_ascii_lowercase().as_str());
    // SQLite 는 `sqlite::memory:` 처럼 `//` 없는 형태도 쓴다. sqlx 는 소문자 `sqlite:` 만 떼어 내고
    // 나머지는 파일 이름으로 보므로 대소문자를 구분한다.
    #[cfg(feature = "sqlite")]
    let ok = url.starts_with("sqlite:");
    if ok {
        return Ok(());
    }
    Err(format!(
        "DATABASE_URL 스킴('{scheme}')이 이 빌드의 DB({})와 맞지 않습니다. 다른 DB 용으로 빌드하려면 cargo feature 를 바꾸세요.",
        URL_SCHEMES[0]
    ))
}

/// `?` 자리표시자를 이 빌드의 DB 형식으로 바꾼다. MySQL·MariaDB·SQLite 는 그대로 둔다.
/// PostgreSQL 은 `$1, $2 …` 로 바꾸며 작은따옴표·큰따옴표 문자열 안의 `?` 는 건드리지 않는다.
#[cfg(not(feature = "postgres"))]
pub fn sql(q: &str) -> Cow<'_, str> {
    Cow::Borrowed(q)
}

#[cfg(feature = "postgres")]
pub fn sql(q: &str) -> Cow<'_, str> {
    to_dollar_placeholders(q)
}

#[cfg_attr(not(feature = "postgres"), allow(dead_code))]
fn to_dollar_placeholders(q: &str) -> Cow<'_, str> {
    if !q.contains('?') {
        return Cow::Borrowed(q);
    }
    let mut out = String::with_capacity(q.len() + 8);
    let mut n = 0u32;
    let mut quote: Option<char> = None;
    for c in q.chars() {
        match quote {
            Some(open) => {
                // 따옴표 안에서 같은 따옴표가 두 번 오면 이스케이프(`''`)이고, 상태 전환이 두 번 일어나 결과가 같다
                if c == open {
                    quote = None;
                }
                out.push(c);
            }
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    out.push(c);
                }
                '?' => {
                    n += 1;
                    out.push('$');
                    out.push_str(&n.to_string());
                }
                _ => out.push(c),
            },
        }
    }
    Cow::Owned(out)
}

/// 식별자 인용. 호출 전에 `[A-Za-z0-9_]` 만 들어 있는지 검증해야 한다.
///
/// SQLite 도 백틱을 쓴다. SQLite 는 큰따옴표로 감싼 이름이 없는 컬럼이면 오류 대신 문자열로 읽어,
/// 컬럼 이름 오타가 조용히 통과한다.
#[cfg(any(feature = "mysql", feature = "sqlite"))]
pub fn quote_ident(name: &str) -> String {
    format!("`{name}`")
}

#[cfg(feature = "postgres")]
pub fn quote_ident(name: &str) -> String {
    format!("\"{name}\"")
}

/// 값 일치 비교식(`col = ?`). MySQL 의 기본 콜레이션처럼 대소문자를 무시하도록
/// PostgreSQL 은 양쪽에 `lower()` 를 씌운다.
#[cfg(feature = "mysql")]
pub fn eq_ci(col: &str) -> String {
    format!("{col} = ?")
}

#[cfg(feature = "postgres")]
pub fn eq_ci(col: &str) -> String {
    format!("lower(CAST({col} AS TEXT)) = lower(?)")
}

/// SQLite 의 `NOCASE` 는 ASCII 영문자만 대소문자를 무시한다(`É` 와 `é` 는 다른 값이다).
/// 컬럼을 `COLLATE NOCASE` 로 선언하면 이 비교가 인덱스를 쓴다.
#[cfg(feature = "sqlite")]
pub fn eq_ci(col: &str) -> String {
    format!("{col} = ? COLLATE NOCASE")
}

/// 현재 시각(UTC) SQL 식. `TIMESTAMP`/`TIMESTAMPTZ` 컬럼과 비교·대입한다.
#[cfg(feature = "mysql")]
pub const UTC_NOW: &str = "UTC_TIMESTAMP()";
#[cfg(feature = "postgres")]
pub const UTC_NOW: &str = "now()";
/// SQLite 에는 시각 타입이 없어 `CURRENT_TIMESTAMP` 와 같은 `YYYY-MM-DD HH:MM:SS` 문자열로 비교한다.
/// `DateTime<Utc>` 를 직접 `.bind()` 하면 `T` 가 든 RFC 3339 문자열이 되어 순서가 어긋나므로
/// `.naive_utc()` 로 바꿔 바인딩한다([`crate::db_value::DbValue`] 는 알아서 바꾼다).
#[cfg(feature = "sqlite")]
pub const UTC_NOW: &str = "datetime('now')";

/// 시간 간격 식. `n` 은 SQL 조각(`?` 또는 숫자 리터럴), `unit` 은 `MINUTE|HOUR|DAY|MONTH`.
/// `format!("{UTC_NOW} - {}", interval("?", "DAY"))` 처럼 쓰고 정수를 바인딩한다.
///
/// SQLite 에는 간격 타입이 없어 이 함수가 없다. 세 DB 에서 모두 도는 코드는 [`utc_ago`]·[`utc_after`] 를 쓴다.
#[cfg(feature = "mysql")]
pub(crate) fn interval(n: &str, unit: &str) -> String {
    format!("INTERVAL {n} {unit}")
}

#[cfg(feature = "postgres")]
pub(crate) fn interval(n: &str, unit: &str) -> String {
    let field = match unit.to_ascii_uppercase().as_str() {
        "SECOND" => "secs",
        "MINUTE" => "mins",
        "HOUR" => "hours",
        "DAY" => "days",
        "MONTH" => "months",
        other => panic!("지원하지 않는 시간 단위: {other}"),
    };
    format!("make_interval({field} => CAST({n} AS INTEGER))")
}

/// 현재 시각(UTC)에서 `n` 만큼 앞선 시각 식. `n`·`unit` 은 SQL 조각(`?` 또는 숫자 리터럴)과
/// `SECOND|MINUTE|HOUR|DAY|MONTH` 이다: `format!("created_at < {}", utc_ago("?", "DAY"))`.
#[cfg(not(feature = "sqlite"))]
pub fn utc_ago(n: &str, unit: &str) -> String {
    format!("({UTC_NOW} - {})", interval(n, unit))
}

/// 현재 시각(UTC)에서 `n` 만큼 지난 시각 식. 인자는 [`utc_ago`] 와 같다.
#[cfg(not(feature = "sqlite"))]
pub fn utc_after(n: &str, unit: &str) -> String {
    format!("({UTC_NOW} + {})", interval(n, unit))
}

#[cfg(feature = "sqlite")]
pub fn utc_ago(n: &str, unit: &str) -> String {
    sqlite_shift(&format!("-CAST({n} AS INTEGER)"), unit)
}

#[cfg(feature = "sqlite")]
pub fn utc_after(n: &str, unit: &str) -> String {
    sqlite_shift(&format!("CAST({n} AS INTEGER)"), unit)
}

#[cfg(feature = "sqlite")]
fn sqlite_shift(amount: &str, unit: &str) -> String {
    // `floor`: 없는 날짜(2월 31일)를 다음 달로 넘기지 않고 MySQL·PostgreSQL 처럼 말일로 맞춘다
    let (field, floor) = match unit.to_ascii_uppercase().as_str() {
        "SECOND" => ("seconds", ""),
        "MINUTE" => ("minutes", ""),
        "HOUR" => ("hours", ""),
        "DAY" => ("days", ""),
        "MONTH" => ("months", ", 'floor'"),
        other => panic!("지원하지 않는 시간 단위: {other}"),
    };
    format!("datetime('now', ({amount}) || ' {field}'{floor})")
}

/// `CAST(x AS <SIGNED>)` 에 쓰는 부호 있는 정수 타입 이름(MySQL 은 `SIGNED`).
#[cfg(feature = "mysql")]
pub const SIGNED: &str = "SIGNED";
#[cfg(feature = "postgres")]
pub const SIGNED: &str = "BIGINT";
#[cfg(feature = "sqlite")]
pub const SIGNED: &str = "INTEGER";

/// 다른 워커가 잡은 행을 건너뛰는 행 잠금 절. SQLite 는 행 잠금이 없어 비어 있고,
/// 대신 [`begin_write`] 가 쓰기 트랜잭션을 한 번에 하나로 만든다.
#[cfg(not(feature = "sqlite"))]
pub(crate) const SKIP_LOCKED: &str = "FOR UPDATE SKIP LOCKED";
#[cfg(feature = "sqlite")]
pub(crate) const SKIP_LOCKED: &str = "";

/// 읽은 값으로 쓰는 트랜잭션을 시작한다.
///
/// SQLite 의 기본 트랜잭션은 읽기로 시작했다가 쓸 때 잠금을 올리는데, 그 사이 다른 연결이 쓰면
/// `busy_timeout` 과 상관없이 바로 `database is locked` 로 실패한다. `BEGIN IMMEDIATE` 는 처음부터
/// 쓰기 잠금을 기다려 얻는다. MySQL·PostgreSQL 은 보통의 `begin()` 과 같다.
pub async fn begin_write(
    db: &crate::db::DbPool,
) -> Result<sqlx::Transaction<'static, crate::db::Db>, sqlx::Error> {
    #[cfg(feature = "sqlite")]
    {
        db.begin_with("BEGIN IMMEDIATE").await
    }
    #[cfg(not(feature = "sqlite"))]
    {
        db.begin().await
    }
}

/// 중복 키면 건너뛰는 삽입. `cols`·`values` 는 괄호 안 내용이다.
#[cfg(feature = "mysql")]
pub fn insert_ignore(table: &str, cols: &str, values: &str) -> String {
    format!("INSERT IGNORE INTO {table} ({cols}) VALUES ({values})")
}

#[cfg(feature = "postgres")]
pub fn insert_ignore(table: &str, cols: &str, values: &str) -> String {
    format!("INSERT INTO {table} ({cols}) VALUES ({values}) ON CONFLICT DO NOTHING")
}

#[cfg(feature = "sqlite")]
pub fn insert_ignore(table: &str, cols: &str, values: &str) -> String {
    format!("INSERT OR IGNORE INTO {table} ({cols}) VALUES ({values})")
}

/// SQL 문자열을 이 빌드의 DB 형식으로 바꾼다. 감사(`SqlSafeStr`)를 통과한 문자열만 받으며,
/// 자리표시자 번호만 바꾸므로 변환 결과도 같은 안전성을 유지한다.
fn prepare(q: impl SqlSafeStr) -> SqlStr {
    let q = q.into_sql_str();
    #[cfg(feature = "postgres")]
    if let Cow::Owned(converted) = to_dollar_placeholders(q.as_str()) {
        // 감사된 SQL 에서 `?` → `$n` 만 바꾼 결과다(새 내용이 끼어들지 않는다).
        return AssertSqlSafe(converted).into_sql_str();
    }
    q
}

type Args = <crate::db::Db as sqlx::Database>::Arguments;

/// `sqlx::query` 와 같지만 `?` 자리표시자를 이 빌드의 DB 형식으로 바꿔 준다.
/// sqlx 0.9 부터 문자열 리터럴이 아닌 SQL 은 `AssertSqlSafe(..)` 로 감싸 넘긴다(감사 책임은 호출자).
pub fn query<'q>(q: impl SqlSafeStr) -> sqlx::query::Query<'q, crate::db::Db, Args> {
    sqlx::query::<crate::db::Db>(prepare(q))
}

/// `sqlx::query_as` 의 방언 대응판.
pub fn query_as<'q, O>(q: impl SqlSafeStr) -> sqlx::query::QueryAs<'q, crate::db::Db, O, Args>
where
    O: for<'r> sqlx::FromRow<'r, crate::db::DbRow>,
{
    sqlx::query_as::<crate::db::Db, O>(prepare(q))
}

/// `sqlx::query_scalar` 의 방언 대응판.
pub fn query_scalar<'q, O>(
    q: impl SqlSafeStr,
) -> sqlx::query::QueryScalar<'q, crate::db::Db, O, Args>
where
    (O,): for<'r> sqlx::FromRow<'r, crate::db::DbRow>,
{
    sqlx::query_scalar::<crate::db::Db, O>(prepare(q))
}

/// 삽입한 행의 `id` 를 돌려주는 INSERT. MySQL 은 `last_insert_id`, SQLite 는
/// `last_insert_rowid`, PostgreSQL 은 `RETURNING id`.
/// 기본 키 컬럼 이름이 `id` 인 테이블에만 쓴다.
pub struct InsertId<'q> {
    #[cfg(not(feature = "postgres"))]
    inner: sqlx::query::Query<'q, crate::db::Db, Args>,
    #[cfg(feature = "postgres")]
    inner: sqlx::query::QueryScalar<'q, crate::db::Db, i64, Args>,
}

pub fn insert_id<'q>(q: impl SqlSafeStr) -> InsertId<'q> {
    #[cfg(not(feature = "postgres"))]
    {
        InsertId { inner: query(q) }
    }
    #[cfg(feature = "postgres")]
    {
        // 감사된 SQL 뒤에 고정 문구만 붙인다.
        let sql = format!("{} RETURNING id", prepare(q).as_str());
        InsertId {
            inner: sqlx::query_scalar::<crate::db::Db, i64>(AssertSqlSafe(sql)),
        }
    }
}

impl<'q> InsertId<'q> {
    pub fn bind<T>(mut self, value: T) -> Self
    where
        T: 'q + sqlx::Encode<'q, crate::db::Db> + sqlx::Type<crate::db::Db>,
    {
        self.inner = self.inner.bind(value);
        self
    }

    pub async fn fetch<'e, E>(self, executor: E) -> Result<u64, sqlx::Error>
    where
        'q: 'e,
        E: sqlx::Executor<'e, Database = crate::db::Db>,
    {
        #[cfg(feature = "mysql")]
        {
            Ok(self.inner.execute(executor).await?.last_insert_id())
        }
        #[cfg(feature = "postgres")]
        {
            Ok(self.inner.fetch_one(executor).await?.max(0) as u64)
        }
        #[cfg(feature = "sqlite")]
        {
            let id = self.inner.execute(executor).await?.last_insert_rowid();
            Ok(id.max(0) as u64)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{to_dollar_placeholders as ph, *};

    #[test]
    fn placeholders_are_numbered_in_order() {
        assert_eq!(ph("a = ? AND b = ?"), "a = $1 AND b = $2");
    }

    #[test]
    fn question_marks_inside_literals_are_kept() {
        assert_eq!(ph("x = '?' AND y = ?"), "x = '?' AND y = $1");
        assert_eq!(ph("x = 'it''s ?' AND y = ?"), "x = 'it''s ?' AND y = $1");
        assert_eq!(ph("\"a?\" = ?"), "\"a?\" = $1");
    }

    #[test]
    fn url_scheme_must_match_backend() {
        use super::{check_url_scheme, URL_SCHEMES};
        assert!(check_url_scheme(&format!("{}://u:p@h/db", URL_SCHEMES[0])).is_ok());
        #[cfg(not(feature = "sqlite"))]
        assert!(check_url_scheme("sqlite://x").is_err());
        #[cfg(feature = "sqlite")]
        {
            assert!(check_url_scheme("sqlite::memory:").is_ok());
            assert!(check_url_scheme("sqlite:app.db").is_ok());
            assert!(check_url_scheme("SQLITE://app.db").is_err());
            assert!(check_url_scheme("mysql://u:p@h/db").is_err());
        }
        assert!(check_url_scheme("no-scheme").is_err());
    }

    #[test]
    fn no_placeholder_borrows() {
        assert!(matches!(ph("SELECT 1"), std::borrow::Cow::Borrowed(_)));
    }

    #[tokio::test]
    async fn utc_shift_expressions_run_on_the_database() {
        let Some(db) = crate::testing::test_db().await else {
            return;
        };
        for unit in ["SECOND", "MINUTE", "HOUR", "DAY", "MONTH"] {
            let sql = format!(
                "SELECT CASE WHEN {} < {UTC_NOW} AND {UTC_NOW} < {} THEN 1 ELSE 0 END",
                utc_ago("?", unit),
                utc_after("?", unit)
            );
            let ok: i32 = query_scalar(sqlx::AssertSqlSafe(sql))
                .bind(2)
                .bind(2)
                .fetch_one(&db.pool)
                .await
                .unwrap();
            assert_eq!(ok, 1, "{unit}");
        }
    }

    /// 컬럼 이름 오타가 문자열 비교로 바뀌어 조용히 통과하면 안 된다(SQLite 의 큰따옴표 동작).
    #[tokio::test]
    async fn quoted_unknown_column_is_an_error() {
        let Some(db) = crate::testing::test_db().await else {
            return;
        };
        db.exec_script("CREATE TABLE quoted (id INT)").await;
        let sql = format!(
            "SELECT COUNT(*) FROM quoted WHERE {} = 1",
            quote_ident("typo")
        );
        let result = query_scalar::<i64>(sqlx::AssertSqlSafe(sql))
            .fetch_one(&db.pool)
            .await;
        assert!(result.is_err());
    }

    /// 읽고 쓰는 트랜잭션이 겹쳐도 SQLite 가 `database is locked` 로 실패하지 않아야 한다.
    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn begin_write_serializes_read_then_write() {
        let Some(db) = crate::testing::test_db().await else {
            return;
        };
        db.exec_script("CREATE TABLE counter (n INTEGER); INSERT INTO counter VALUES (0)")
            .await;
        let tasks: Vec<_> = (0..20)
            .map(|_| {
                let pool = db.pool.clone();
                tokio::spawn(async move {
                    let mut tx = begin_write(&pool).await.unwrap();
                    let n: i64 = query_scalar("SELECT n FROM counter")
                        .fetch_one(&mut *tx)
                        .await
                        .unwrap();
                    query("UPDATE counter SET n = ?")
                        .bind(n + 1)
                        .execute(&mut *tx)
                        .await
                        .unwrap();
                    tx.commit().await.unwrap();
                })
            })
            .collect();
        for task in tasks {
            task.await.unwrap();
        }
        let n: i64 = query_scalar("SELECT n FROM counter")
            .fetch_one(&db.pool)
            .await
            .unwrap();
        assert_eq!(n, 20);
    }
}
