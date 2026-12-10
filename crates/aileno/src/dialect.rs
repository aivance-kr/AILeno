//! DB 방언 차이를 한곳에 모은다. 손으로 쓰는 SQL 은 `?` 자리표시자로 쓰고 [`sql`] 을 거친다.

use std::borrow::Cow;

/// 현재 시각(유닉스 초, UTC) SQL 식.
#[cfg(feature = "mysql")]
pub const EPOCH_NOW: &str = "UNIX_TIMESTAMP()";
#[cfg(feature = "postgres")]
pub const EPOCH_NOW: &str = "(EXTRACT(EPOCH FROM now())::bigint)";

/// 이 빌드가 받는 `DATABASE_URL` 스킴. MariaDB 는 `mysql://` 또는 `mariadb://` 를 쓴다.
#[cfg(feature = "mysql")]
pub const URL_SCHEMES: &[&str] = &["mysql", "mariadb"];
#[cfg(feature = "postgres")]
pub const URL_SCHEMES: &[&str] = &["postgres", "postgresql"];

/// 실제로 접속하지 않는 지연 풀용 더미 URL.
pub fn dummy_url(db_name: &str) -> String {
    format!("{}://localhost/{db_name}", URL_SCHEMES[0])
}

/// `DATABASE_URL` 스킴이 빌드한 DB 백엔드와 맞는지 확인한다. 어긋나면 사람이 알아볼 오류 문구를 돌려준다.
pub fn check_url_scheme(url: &str) -> Result<(), String> {
    let scheme = url.split("://").next().unwrap_or("");
    if url.contains("://") && URL_SCHEMES.contains(&scheme.to_ascii_lowercase().as_str()) {
        return Ok(());
    }
    Err(format!(
        "DATABASE_URL 스킴('{scheme}')이 이 빌드의 DB({})와 맞지 않습니다. 다른 DB 용으로 빌드하려면 cargo feature 를 바꾸세요.",
        URL_SCHEMES[0]
    ))
}

/// `?` 자리표시자를 이 빌드의 DB 형식으로 바꾼다. MySQL·MariaDB 는 그대로 둔다.
/// PostgreSQL 은 `$1, $2 …` 로 바꾸며 작은따옴표·큰따옴표 문자열 안의 `?` 는 건드리지 않는다.
#[cfg(feature = "mysql")]
pub fn sql(q: &str) -> Cow<'_, str> {
    Cow::Borrowed(q)
}

#[cfg(feature = "postgres")]
pub fn sql(q: &str) -> Cow<'_, str> {
    to_dollar_placeholders(q)
}

#[cfg_attr(feature = "mysql", allow(dead_code))]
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
#[cfg(feature = "mysql")]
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

/// 현재 시각(UTC) SQL 식. `TIMESTAMP`/`TIMESTAMPTZ` 컬럼과 비교·대입한다.
#[cfg(feature = "mysql")]
pub const UTC_NOW: &str = "UTC_TIMESTAMP()";
#[cfg(feature = "postgres")]
pub const UTC_NOW: &str = "now()";

/// 시간 간격 식. `n` 은 SQL 조각(`?` 또는 숫자 리터럴), `unit` 은 `MINUTE|HOUR|DAY|MONTH`.
/// `format!("{UTC_NOW} - {}", interval("?", "DAY"))` 처럼 쓰고 정수를 바인딩한다.
#[cfg(feature = "mysql")]
pub fn interval(n: &str, unit: &str) -> String {
    format!("INTERVAL {n} {unit}")
}

#[cfg(feature = "postgres")]
pub fn interval(n: &str, unit: &str) -> String {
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

/// `CAST(x AS <SIGNED>)` 에 쓰는 부호 있는 정수 타입 이름(MySQL 은 `SIGNED`).
#[cfg(feature = "mysql")]
pub const SIGNED: &str = "SIGNED";
#[cfg(feature = "postgres")]
pub const SIGNED: &str = "BIGINT";

/// 중복 키면 건너뛰는 삽입. `cols`·`values` 는 괄호 안 내용이다.
#[cfg(feature = "mysql")]
pub fn insert_ignore(table: &str, cols: &str, values: &str) -> String {
    format!("INSERT IGNORE INTO {table} ({cols}) VALUES ({values})")
}

#[cfg(feature = "postgres")]
pub fn insert_ignore(table: &str, cols: &str, values: &str) -> String {
    format!("INSERT INTO {table} ({cols}) VALUES ({values}) ON CONFLICT DO NOTHING")
}

/// 변환한 SQL 을 `'static` 으로 한 번만 만들어 재사용한다. 호출 지점마다 SQL 문자열이 정해져 있어
/// (동적 `IN (?, …)` 목록도 길이가 몇 가지뿐) 개수가 한정된다.
#[cfg(feature = "postgres")]
fn leak_cached(sql: String) -> &'static str {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let mut cache = CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(found) = cache.get(&sql) {
        return found;
    }
    let leaked: &'static str = Box::leak(sql.clone().into_boxed_str());
    cache.insert(sql, leaked);
    leaked
}

#[cfg(feature = "mysql")]
fn prepare(q: &str) -> &str {
    q
}

#[cfg(feature = "postgres")]
fn prepare(q: &str) -> &str {
    match to_dollar_placeholders(q) {
        Cow::Borrowed(_) => q,
        Cow::Owned(converted) => leak_cached(converted),
    }
}

type Args<'q> = <crate::db::Db as sqlx::Database>::Arguments<'q>;

/// `sqlx::query` 와 같지만 `?` 자리표시자를 이 빌드의 DB 형식으로 바꿔 준다.
pub fn query(q: &str) -> sqlx::query::Query<'_, crate::db::Db, Args<'_>> {
    sqlx::query::<crate::db::Db>(prepare(q))
}

/// `sqlx::query_as` 의 방언 대응판.
pub fn query_as<'q, O>(q: &'q str) -> sqlx::query::QueryAs<'q, crate::db::Db, O, Args<'q>>
where
    O: for<'r> sqlx::FromRow<'r, crate::db::DbRow>,
{
    sqlx::query_as::<crate::db::Db, O>(prepare(q))
}

/// `sqlx::query_scalar` 의 방언 대응판.
pub fn query_scalar<'q, O>(q: &'q str) -> sqlx::query::QueryScalar<'q, crate::db::Db, O, Args<'q>>
where
    (O,): for<'r> sqlx::FromRow<'r, crate::db::DbRow>,
{
    sqlx::query_scalar::<crate::db::Db, O>(prepare(q))
}

/// 삽입한 행의 `id` 를 돌려주는 INSERT. MySQL 은 `last_insert_id`, PostgreSQL 은 `RETURNING id`.
/// 기본 키 컬럼 이름이 `id` 인 테이블에만 쓴다.
pub struct InsertId<'q> {
    #[cfg(feature = "mysql")]
    inner: sqlx::query::Query<'q, crate::db::Db, Args<'q>>,
    #[cfg(feature = "postgres")]
    inner: sqlx::query::QueryScalar<'q, crate::db::Db, i64, Args<'q>>,
}

pub fn insert_id(q: &str) -> InsertId<'_> {
    #[cfg(feature = "mysql")]
    {
        InsertId { inner: query(q) }
    }
    #[cfg(feature = "postgres")]
    {
        let sql = leak_cached(match to_dollar_placeholders(q) {
            Cow::Borrowed(b) => format!("{b} RETURNING id"),
            Cow::Owned(o) => format!("{o} RETURNING id"),
        });
        InsertId {
            inner: sqlx::query_scalar::<crate::db::Db, i64>(sql),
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
    }
}

#[cfg(test)]
mod tests {
    use super::to_dollar_placeholders as ph;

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
        assert!(check_url_scheme("sqlite://x").is_err());
        assert!(check_url_scheme("no-scheme").is_err());
    }

    #[test]
    fn no_placeholder_borrows() {
        assert!(matches!(ph("SELECT 1"), std::borrow::Cow::Borrowed(_)));
    }
}
