use crate::core::{AppError, Ctx};
use crate::db_value::DbValue;
use crate::dialect;
use async_trait::async_trait;
use minijinja::value::{Enumerator, Object, Value};
use serde::{Serialize, Serializer};
use sqlx::{migrate::Migrator, pool::PoolOptions, AssertSqlSafe, FromRow, QueryBuilder};
use std::{collections::BTreeMap, fmt::Display, sync::Arc, time::Duration};

/// 이 빌드가 쓰는 DB 드라이버. 앱·스텁은 sqlx 의 DB 별 타입 대신 아래 별칭을 쓴다.
#[cfg(feature = "mysql")]
pub type Db = sqlx::MySql;
#[cfg(feature = "postgres")]
pub type Db = sqlx::Postgres;
#[cfg(feature = "sqlite")]
pub type Db = sqlx::Sqlite;
/// 커넥션 풀 (`ctx.db`).
pub type DbPool = sqlx::Pool<Db>;
/// 조회 결과 행.
pub type DbRow = <Db as sqlx::Database>::Row;

/// `DATABASE_URL` 로 커넥션 풀을 만든다. 스킴이 이 빌드의 DB 와 다르면 오류다.
///
/// SQLite 는 URL 에 없는 설정을 아래처럼 채운다.
/// - WAL, 외래 키 검사, 쓰기 잠금 대기 5초. 파일과 상위 폴더가 없으면 만든다(`?mode=` 를 쓰면 그 값을 따른다).
/// - `sqlite::memory:` 는 연결 하나를 닫지 않고 계속 쓴다. 메모리 DB 는 연결이 모두 닫히면 사라지고,
///   여러 연결이 캐시를 공유하면 `busy_timeout` 이 듣지 않는 잠금 오류가 난다.
///
/// 풀 크기 외의 설정은 기본값이다. `App::from_config`는 `DB_*` 환경변수를 모두 적용한다.
pub async fn connect(url: &str, max_connections: u32) -> Result<DbPool, sqlx::Error> {
    connect_with(url, PoolSettings::new(max_connections)).await
}

/// 커넥션 풀 설정 (`DB_MAX_CONNECTIONS`, `DB_MIN_CONNECTIONS`, `DB_ACQUIRE_TIMEOUT_SECS`,
/// `DB_IDLE_TIMEOUT_SECS`, `DB_MAX_LIFETIME_SECS`)
#[derive(Debug, Clone, Copy)]
pub(crate) struct PoolSettings {
    pub max_connections: u32,
    pub min_connections: u32,
    /// 빈 연결을 기다리는 최대 시간. 넘으면 `PoolTimedOut`(응답은 503)
    pub acquire_timeout: Duration,
    /// 쓰지 않는 연결을 닫기까지의 시간. `None`이면 닫지 않는다
    pub idle_timeout: Option<Duration>,
    /// 연결을 새로 바꾸기까지의 시간. `None`이면 바꾸지 않는다
    pub max_lifetime: Option<Duration>,
}

impl PoolSettings {
    /// 풀 크기만 정하고 나머지는 기본값(환경변수 기본값과 같다)
    pub fn new(max_connections: u32) -> Self {
        Self {
            max_connections,
            min_connections: 0,
            acquire_timeout: Duration::from_secs(30),
            idle_timeout: Some(Duration::from_secs(600)),
            max_lifetime: Some(Duration::from_secs(1800)),
        }
    }

    pub fn from_config(config: &crate::config::AppConfig) -> Self {
        Self {
            max_connections: config.db_max_connections,
            min_connections: config.db_min_connections,
            acquire_timeout: Duration::from_secs(config.db_acquire_timeout_secs),
            idle_timeout: crate::config::secs_or_off(config.db_idle_timeout_secs),
            max_lifetime: crate::config::secs_or_off(config.db_max_lifetime_secs),
        }
    }

    /// 부팅은 되지만 요청을 처리하지 못하게 되는 값을 미리 거른다.
    pub fn check(&self) -> Result<(), String> {
        if self.max_connections == 0 {
            return Err("DB_MAX_CONNECTIONS 는 1 이상이어야 합니다.".into());
        }
        if self.min_connections > self.max_connections {
            return Err(format!(
                "DB_MIN_CONNECTIONS({}) 는 DB_MAX_CONNECTIONS({}) 보다 클 수 없습니다.",
                self.min_connections, self.max_connections
            ));
        }
        if self.acquire_timeout.is_zero() {
            return Err("DB_ACQUIRE_TIMEOUT_SECS 는 1 이상이어야 합니다.".into());
        }
        Ok(())
    }

    fn options(&self) -> PoolOptions<Db> {
        PoolOptions::new()
            .max_connections(self.max_connections)
            .min_connections(self.min_connections)
            .acquire_timeout(self.acquire_timeout)
            .idle_timeout(self.idle_timeout)
            .max_lifetime(self.max_lifetime)
    }
}

/// [`connect`]와 같지만 풀 설정을 모두 받는다.
pub(crate) async fn connect_with(url: &str, settings: PoolSettings) -> Result<DbPool, sqlx::Error> {
    dialect::check_url_scheme(url).map_err(|e| sqlx::Error::Configuration(e.into()))?;
    settings
        .check()
        .map_err(|e| sqlx::Error::Configuration(e.into()))?;
    let pool = settings.options();
    #[cfg(not(feature = "sqlite"))]
    {
        pool.connect(url).await
    }
    #[cfg(feature = "sqlite")]
    {
        connect_sqlite(pool, url).await
    }
}

/// DB 파일을 소유자 전용(0600)으로 미리 만든다. 비밀번호 해시와 세션이 들어 있고,
/// SQLite 는 `-wal`·`-shm` 을 DB 파일과 같은 권한으로 만든다. 이미 있으면 그대로 둔다.
#[cfg(feature = "sqlite")]
fn create_private_file(path: &std::path::Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        crate::session_file::create_private_dir(dir, "DATABASE_URL")?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    match options.open(path) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(e),
        _ => Ok(()),
    }
}

#[cfg(feature = "sqlite")]
async fn connect_sqlite(pool: PoolOptions<Db>, url: &str) -> Result<DbPool, sqlx::Error> {
    use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode};

    let options: SqliteConnectOptions = url.parse()?;
    let options = options
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5));
    let (path, params) = url.split_once('?').unwrap_or((url, ""));
    let param = |key: &str| {
        params
            .split('&')
            .filter_map(|p| p.split_once('='))
            .find_map(|(k, v)| (k == key).then_some(v))
    };
    let mode = param("mode");

    if path.ends_with(":memory:") || mode == Some("memory") {
        return pool
            .max_connections(1)
            .min_connections(1)
            .idle_timeout(None)
            .max_lifetime(None)
            .connect_with(options)
            .await;
    }
    // 읽기 전용 DB 는 저널 방식을 바꿀 수 없다
    if mode == Some("ro") || param("immutable") == Some("true") {
        return pool.connect_with(options).await;
    }
    let mut options = options.journal_mode(SqliteJournalMode::Wal);
    if mode.is_none() || mode == Some("rwc") {
        create_private_file(options.get_filename())?;
        options = options.create_if_missing(true);
    }
    pool.connect_with(options).await
}

/// 가장 최근에 적용된 마이그레이션 1건만 되돌린다. 되돌린 버전을 반환하고, 적용된 것이 없으면 `None`.
pub(crate) async fn rollback_latest(
    db: &DbPool,
    migrator: &Migrator,
) -> Result<Option<i64>, AppError> {
    let versions: Vec<i64> = sqlx::query_scalar(
        "SELECT version FROM _sqlx_migrations WHERE success = TRUE ORDER BY version DESC LIMIT 2",
    )
    .fetch_all(db)
    .await?;
    let Some(&latest) = versions.first() else {
        return Ok(None);
    };
    // undo(target)은 target 버전보다 큰 마이그레이션을 모두 되돌린다 → 직전 버전(없으면 0)을 목표로 지정
    let target = versions.get(1).copied().unwrap_or(0);
    migrator.undo(db, target).await?;
    Ok(Some(latest))
}

/// `LIKE` 연산자. MySQL 의 기본 콜레이션처럼 대소문자를 무시하도록 PostgreSQL 은 `ILIKE`.
/// SQLite 의 `LIKE` 는 ASCII 영문자만 대소문자를 무시한다.
#[cfg(not(feature = "postgres"))]
const LIKE_OP: &str = "LIKE";
#[cfg(feature = "postgres")]
const LIKE_OP: &str = "ILIKE";

/// 대소문자 무시 일치. MySQL 은 콜레이션이 이미 무시하므로 `=`, PostgreSQL 은 `lower()` 비교,
/// SQLite 는 `COLLATE NOCASE`(ASCII 만).
#[cfg(feature = "mysql")]
const CI_EQ_OP: &str = "=";
#[cfg(not(feature = "mysql"))]
const CI_EQ_OP: &str = "=ci";

/// 컬럼/테이블 식별자 검증 (SQL 인젝션 방지). 영숫자, `_`, `.`만 허용.
fn check_ident(s: &str) -> Result<(), AppError> {
    let ok = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        && !s.starts_with(|c: char| c.is_ascii_digit());
    if ok {
        Ok(())
    } else {
        Err(AppError::msg(format!("허용되지 않는 식별자입니다: {s}")))
    }
}

#[async_trait]
pub trait Model: Sized + Send + Sync + Unpin + Serialize + for<'r> FromRow<'r, DbRow> {
    const TABLE: &'static str;
    const PRIMARY_KEY: &'static str = "id";

    /// 체이닝 쿼리 빌더 시작
    fn query() -> ModelBuilder<Self> {
        ModelBuilder::new(Self::TABLE)
    }

    async fn find(db: &DbPool, id: i64) -> Result<Option<Self>, AppError> {
        let sql = format!(
            "SELECT * FROM {} WHERE {} = ? LIMIT 1",
            Self::TABLE,
            Self::PRIMARY_KEY
        );
        // TABLE·PRIMARY_KEY 는 모델 정의 상수다(id 는 bind).
        Ok(dialect::query_as::<Self>(AssertSqlSafe(sql))
            .bind(id)
            .fetch_optional(db)
            .await?)
    }

    async fn all(db: &DbPool) -> Result<Vec<Self>, AppError> {
        let sql = format!("SELECT * FROM {}", Self::TABLE);
        Ok(sqlx::query_as::<_, Self>(AssertSqlSafe(sql))
            .fetch_all(db)
            .await?)
    }

    /// 삽입 후 `last_insert_id` 반환. 한 호출의 값 타입은 하나다(예: `&str`끼리).
    /// 타입을 섞으려면 [`DbValue`] 로 감싼다: `&[("qty", 5.into()), ("label", "a".into())]`.
    async fn insert<V: Into<DbValue> + Clone + Send + Sync>(
        db: &DbPool,
        data: &[(&str, V)],
    ) -> Result<u64, AppError> {
        if data.is_empty() {
            return Err(AppError::msg("insert 데이터가 비어 있습니다."));
        }
        let mut b: QueryBuilder<Db> = QueryBuilder::new(format!("INSERT INTO {} (", Self::TABLE));
        let mut cols = b.separated(", ");
        for (col, _) in data {
            check_ident(col)?;
            cols.push(*col);
        }
        cols.push_unseparated(") VALUES (");
        for (i, (_, v)) in data.iter().enumerate() {
            if i > 0 {
                b.push(", ");
            }
            v.clone().into().push(&mut b);
        }
        b.push(")");
        #[cfg(feature = "mysql")]
        {
            Ok(b.build().execute(db).await?.last_insert_id())
        }
        #[cfg(feature = "sqlite")]
        {
            let id = b.build().execute(db).await?.last_insert_rowid();
            Ok(id.max(0) as u64)
        }
        #[cfg(feature = "postgres")]
        {
            b.push(format!(" RETURNING {}", Self::PRIMARY_KEY));
            let id: i64 = b.build_query_scalar().fetch_one(db).await?;
            Ok(id.max(0) as u64)
        }
    }

    async fn update<V: Into<DbValue> + Clone + Send + Sync>(
        db: &DbPool,
        id: i64,
        data: &[(&str, V)],
    ) -> Result<bool, AppError> {
        if data.is_empty() {
            return Err(AppError::msg("update 데이터가 비어 있습니다."));
        }
        let mut b: QueryBuilder<Db> = QueryBuilder::new(format!("UPDATE {} SET ", Self::TABLE));
        for (i, (col, v)) in data.iter().enumerate() {
            check_ident(col)?;
            if i > 0 {
                b.push(", ");
            }
            b.push(format!("{col} = "));
            v.clone().into().push(&mut b);
        }
        b.push(format!(" WHERE {} = ", Self::PRIMARY_KEY));
        b.push_bind(id);
        Ok(b.build().execute(db).await?.rows_affected() > 0)
    }

    async fn delete(db: &DbPool, id: i64) -> Result<bool, AppError> {
        let sql = format!(
            "DELETE FROM {} WHERE {} = ?",
            Self::TABLE,
            Self::PRIMARY_KEY
        );
        // TABLE·PRIMARY_KEY 는 모델 정의 상수다(id 는 bind).
        Ok(dialect::query(AssertSqlSafe(sql))
            .bind(id)
            .execute(db)
            .await?
            .rows_affected()
            > 0)
    }
}

pub struct ModelBuilder<T> {
    table: &'static str,
    wheres: Vec<(String, &'static str, DbValue)>,
    orders: Vec<String>,
    limit: Option<u32>,
    offset: Option<u32>,
    error: Option<AppError>,
    _marker: std::marker::PhantomData<fn() -> T>,
}

impl<T> ModelBuilder<T>
where
    T: Send + Unpin + for<'r> FromRow<'r, DbRow>,
{
    pub fn new(table: &'static str) -> Self {
        Self {
            table,
            wheres: Vec::new(),
            orders: Vec::new(),
            limit: None,
            offset: None,
            error: None,
            _marker: std::marker::PhantomData,
        }
    }

    fn push_where(mut self, col: &str, op: &'static str, val: DbValue) -> Self {
        if let Err(e) = check_ident(col) {
            self.error.get_or_insert(e);
        }
        self.wheres.push((col.to_string(), op, val));
        self
    }

    pub fn where_eq(self, col: &str, val: impl Into<DbValue>) -> Self {
        self.push_where(col, "=", val.into())
    }

    pub fn where_ne(self, col: &str, val: impl Into<DbValue>) -> Self {
        self.push_where(col, "<>", val.into())
    }

    pub fn where_gt(self, col: &str, val: impl Into<DbValue>) -> Self {
        self.push_where(col, ">", val.into())
    }

    pub fn where_lt(self, col: &str, val: impl Into<DbValue>) -> Self {
        self.push_where(col, "<", val.into())
    }

    /// 대소문자를 무시하는 일치 검색. MySQL·MariaDB 의 기본 콜레이션과 같게 PostgreSQL 도
    /// `lower()` 로 비교한다(이메일·태그·slug 용).
    pub fn where_eq_ci(self, col: &str, val: impl Display) -> Self {
        self.push_where(col, CI_EQ_OP, DbValue::Text(val.to_string()))
    }

    /// `LIKE` 검색 (`%`는 직접 포함: `where_like("title", "%공지%")`)
    pub fn where_like(self, col: &str, pattern: impl Display) -> Self {
        self.push_where(col, LIKE_OP, DbValue::Text(pattern.to_string()))
    }

    /// `dir`은 ASC/DESC만 허용 (그 외는 오류)
    pub fn order_by(mut self, col: &str, dir: &str) -> Self {
        let dir = dir.to_ascii_uppercase();
        if let Err(e) = check_ident(col) {
            self.error.get_or_insert(e);
        } else if dir != "ASC" && dir != "DESC" {
            self.error.get_or_insert(AppError::msg(format!(
                "정렬 방향은 ASC/DESC만 가능합니다: {dir}"
            )));
        } else {
            self.orders.push(format!("{col} {dir}"));
        }
        self
    }

    pub fn limit(mut self, limit: u32) -> Self {
        self.limit = Some(limit);
        self
    }

    pub fn offset(mut self, offset: u32) -> Self {
        self.offset = Some(offset);
        self
    }

    fn push_wheres(&self, b: &mut QueryBuilder<Db>) {
        for (i, (col, op, val)) in self.wheres.iter().enumerate() {
            b.push(if i == 0 { " WHERE " } else { " AND " });
            match (*op, val) {
                ("=", DbValue::Null) => {
                    b.push(format!("{col} IS NULL"));
                }
                ("<>", DbValue::Null) => {
                    b.push(format!("{col} IS NOT NULL"));
                }
                #[cfg(feature = "sqlite")]
                ("=ci", _) => {
                    b.push(format!("{col} = "));
                    val.clone().push(b);
                    b.push(" COLLATE NOCASE");
                }
                #[cfg(not(feature = "sqlite"))]
                ("=ci", _) => {
                    b.push(format!("lower(CAST({col} AS TEXT)) = lower("));
                    val.clone().push(b);
                    b.push(")");
                }
                _ => {
                    b.push(format!("{col} {op} "));
                    val.clone().push(b);
                }
            }
        }
    }

    fn build_select(&self) -> QueryBuilder<Db> {
        let mut b = QueryBuilder::new(format!("SELECT * FROM {}", self.table));
        self.push_wheres(&mut b);
        if !self.orders.is_empty() {
            b.push(format!(" ORDER BY {}", self.orders.join(", ")));
        }
        if let Some(limit) = self.limit {
            b.push(format!(" LIMIT {limit}"));
            if let Some(offset) = self.offset {
                b.push(format!(" OFFSET {offset}"));
            }
        }
        b
    }

    fn take_error(&mut self) -> Result<(), AppError> {
        self.error.take().map_or(Ok(()), Err)
    }

    pub async fn get(mut self, db: &DbPool) -> Result<Vec<T>, AppError> {
        self.take_error()?;
        Ok(self
            .build_select()
            .build_query_as::<T>()
            .fetch_all(db)
            .await?)
    }

    pub async fn first(mut self, db: &DbPool) -> Result<Option<T>, AppError> {
        self.take_error()?;
        self.limit = Some(1);
        Ok(self
            .build_select()
            .build_query_as::<T>()
            .fetch_optional(db)
            .await?)
    }

    pub async fn count(mut self, db: &DbPool) -> Result<u64, AppError> {
        self.take_error()?;
        let mut b: QueryBuilder<Db> =
            QueryBuilder::new(format!("SELECT COUNT(*) FROM {}", self.table));
        self.push_wheres(&mut b);
        let n: i64 = b.build_query_scalar().fetch_one(db).await?;
        Ok(n.max(0) as u64)
    }

    /// URL의 `?page=N`을 읽어 페이지네이션한다. `(항목들, Pager)` 반환 — 템플릿에서 `{{ pager.links() | safe }}`.
    pub async fn paginate(mut self, ctx: &Ctx, per_page: u32) -> Result<(Vec<T>, Pager), AppError> {
        self.take_error()?;
        let per_page = per_page.max(1);
        let current = ctx
            .get("page")
            .and_then(|p| p.parse::<u32>().ok())
            .unwrap_or(1)
            .max(1);

        let mut count_b: QueryBuilder<Db> =
            QueryBuilder::new(format!("SELECT COUNT(*) FROM {}", self.table));
        self.push_wheres(&mut count_b);
        let total: i64 = count_b.build_query_scalar().fetch_one(&ctx.db).await?;
        let total = total.max(0) as u64;
        let total_pages = (total.div_ceil(per_page as u64) as u32).max(1);

        self.limit = Some(per_page);
        self.offset = Some((current - 1).saturating_mul(per_page));
        let items = self.get(&ctx.db).await?;

        let query = ctx
            .query
            .iter()
            .filter(|(k, _)| k.as_str() != "page")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        Ok((
            items,
            Pager {
                current_page: current,
                per_page,
                total_items: total,
                total_pages,
                base_path: ctx.path.clone(),
                query,
            },
        ))
    }
}

/// 페이지네이션 정보. 템플릿: `pager.current_page`, `pager.total_items` …, `{{ pager.links() | safe }}`
#[derive(Debug, Clone)]
pub struct Pager {
    pub current_page: u32,
    pub per_page: u32,
    pub total_items: u64,
    pub total_pages: u32,
    base_path: String,
    query: BTreeMap<String, String>,
}

impl Pager {
    fn url(&self, page: u32) -> String {
        let mut pairs: Vec<(&str, String)> = self
            .query
            .iter()
            .map(|(k, v)| (k.as_str(), v.clone()))
            .collect();
        pairs.push(("page", page.to_string()));
        let qs = serde_urlencoded::to_string(&pairs).unwrap_or_default();
        // href 속성 안에서 안전하도록 HTML 이스케이프
        format!("{}?{}", self.base_path, qs)
            .replace('&', "&amp;")
            .replace('"', "&quot;")
    }

    /// Bootstrap 호환 페이지 네비게이션 HTML
    pub fn links(&self) -> String {
        if self.total_pages <= 1 {
            return String::new();
        }
        let cur = self.current_page;
        let mut html = String::from(r#"<nav aria-label="Page navigation"><ul class="pagination">"#);
        if cur > 1 {
            html.push_str(&format!(
                r#"<li class="page-item"><a class="page-link" href="{}">&laquo; 이전</a></li>"#,
                self.url(cur - 1)
            ));
        } else {
            html.push_str(r#"<li class="page-item disabled"><span class="page-link">&laquo; 이전</span></li>"#);
        }
        for p in cur.saturating_sub(2).max(1)..=(cur + 2).min(self.total_pages) {
            if p == cur {
                html.push_str(&format!(
                    r#"<li class="page-item active"><span class="page-link">{p}</span></li>"#
                ));
            } else {
                html.push_str(&format!(
                    r#"<li class="page-item"><a class="page-link" href="{}">{p}</a></li>"#,
                    self.url(p)
                ));
            }
        }
        if cur < self.total_pages {
            html.push_str(&format!(
                r#"<li class="page-item"><a class="page-link" href="{}">다음 &raquo;</a></li>"#,
                self.url(cur + 1)
            ));
        } else {
            html.push_str(r#"<li class="page-item disabled"><span class="page-link">다음 &raquo;</span></li>"#);
        }
        html.push_str("</ul></nav>");
        html
    }
}

impl Object for Pager {
    fn get_value(self: &Arc<Self>, key: &Value) -> Option<Value> {
        match key.as_str()? {
            "current_page" => Some(Value::from(self.current_page)),
            "per_page" => Some(Value::from(self.per_page)),
            "total_items" => Some(Value::from(self.total_items)),
            "total_pages" => Some(Value::from(self.total_pages)),
            _ => None,
        }
    }

    fn enumerate(self: &Arc<Self>) -> Enumerator {
        Enumerator::Str(&["current_page", "per_page", "total_items", "total_pages"])
    }

    fn call_method(
        self: &Arc<Self>,
        _state: &minijinja::State,
        method: &str,
        _args: &[Value],
    ) -> Result<Value, minijinja::Error> {
        match method {
            "links" => Ok(Value::from_safe_string(self.links())),
            _ => Err(minijinja::Error::from(minijinja::ErrorKind::UnknownMethod)),
        }
    }
}

/// `context! { pager }`에 그대로 넣을 수 있도록 Serialize 시 MiniJinja 객체로 전달한다.
impl Serialize for Pager {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Value::from_object(self.clone()).serialize(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pool_settings_reach_the_pool_and_zero_means_unlimited() {
        let settings = PoolSettings {
            max_connections: 7,
            min_connections: 2,
            acquire_timeout: Duration::from_secs(3),
            idle_timeout: Some(Duration::from_secs(60)),
            max_lifetime: None,
        };
        let options = settings.options();
        assert_eq!(options.get_max_connections(), 7);
        assert_eq!(options.get_min_connections(), 2);
        assert_eq!(options.get_acquire_timeout(), Duration::from_secs(3));
        assert_eq!(options.get_idle_timeout(), Some(Duration::from_secs(60)));
        assert_eq!(options.get_max_lifetime(), None);
    }

    #[test]
    fn pool_settings_follow_config_fields() {
        let mut config = crate::config::AppConfig::from_env();
        config.db_max_connections = 8;
        config.db_min_connections = 1;
        config.db_acquire_timeout_secs = 5;
        config.db_idle_timeout_secs = 0;
        config.db_max_lifetime_secs = 90;
        let options = PoolSettings::from_config(&config).options();
        assert_eq!(options.get_max_connections(), 8);
        assert_eq!(options.get_min_connections(), 1);
        assert_eq!(options.get_acquire_timeout(), Duration::from_secs(5));
        assert_eq!(options.get_idle_timeout(), None);
        assert_eq!(options.get_max_lifetime(), Some(Duration::from_secs(90)));
    }

    #[test]
    fn default_pool_settings_match_sqlx_defaults() {
        let ours = PoolSettings::new(10).options();
        let sqlx = PoolOptions::<Db>::new();
        assert_eq!(ours.get_min_connections(), sqlx.get_min_connections());
        assert_eq!(ours.get_acquire_timeout(), sqlx.get_acquire_timeout());
        assert_eq!(ours.get_idle_timeout(), sqlx.get_idle_timeout());
        assert_eq!(ours.get_max_lifetime(), sqlx.get_max_lifetime());
    }

    #[test]
    fn unusable_pool_settings_are_rejected() {
        let ok = PoolSettings::new(10);
        assert!(ok.check().is_ok());
        for (bad, key) in [
            (
                PoolSettings {
                    max_connections: 0,
                    ..ok
                },
                "DB_MAX_CONNECTIONS",
            ),
            (
                PoolSettings {
                    min_connections: 11,
                    ..ok
                },
                "DB_MIN_CONNECTIONS",
            ),
            (
                PoolSettings {
                    acquire_timeout: Duration::ZERO,
                    ..ok
                },
                "DB_ACQUIRE_TIMEOUT_SECS",
            ),
        ] {
            assert!(bad.check().unwrap_err().contains(key), "{key}");
        }
    }

    #[derive(sqlx::FromRow)]
    struct Row {
        #[allow(dead_code)]
        id: i64,
    }

    fn builder() -> ModelBuilder<Row> {
        ModelBuilder::new("posts")
    }

    #[test]
    fn select_sql_is_bound_not_interpolated() {
        let b = builder()
            .where_eq("status", "published' OR '1'='1")
            .where_like("title", "%공지%")
            .order_by("id", "desc")
            .limit(10)
            .offset(20);
        #[cfg(not(feature = "postgres"))]
        let expected = "SELECT * FROM posts WHERE status = ? AND title LIKE ? ORDER BY id DESC LIMIT 10 OFFSET 20";
        #[cfg(feature = "postgres")]
        let expected = "SELECT * FROM posts WHERE status = $1 AND title ILIKE $2 ORDER BY id DESC LIMIT 10 OFFSET 20";
        assert_eq!(b.build_select().sql(), expected);
    }

    #[test]
    fn case_insensitive_eq_follows_dialect() {
        let b = builder().where_eq_ci("email", "A@B.co");
        #[cfg(feature = "mysql")]
        let expected = "SELECT * FROM posts WHERE email = ?";
        #[cfg(feature = "postgres")]
        let expected = "SELECT * FROM posts WHERE lower(CAST(email AS TEXT)) = lower($1)";
        #[cfg(feature = "sqlite")]
        let expected = "SELECT * FROM posts WHERE email = ? COLLATE NOCASE";
        assert_eq!(b.build_select().sql(), expected);
    }

    #[test]
    fn null_where_values_render_is_null() {
        let b = builder()
            .where_eq("deleted_at", None::<i64>)
            .where_ne("used_at", None::<i64>);
        assert_eq!(
            b.build_select().sql(),
            "SELECT * FROM posts WHERE deleted_at IS NULL AND used_at IS NOT NULL"
        );
    }

    #[test]
    fn offset_is_ignored_without_limit() {
        let b = builder().offset(5);
        assert_eq!(b.build_select().sql(), "SELECT * FROM posts");
    }

    #[test]
    fn multiple_orders_are_joined() {
        let b = builder().order_by("a", "ASC").order_by("b", "DESC");
        assert_eq!(
            b.build_select().sql(),
            "SELECT * FROM posts ORDER BY a ASC, b DESC"
        );
    }

    #[test]
    fn check_ident_accepts_plain_and_dotted_names() {
        assert!(check_ident("title").is_ok());
        assert!(check_ident("posts.created_at").is_ok());
        assert!(check_ident("_hidden1").is_ok());
    }

    #[test]
    fn check_ident_rejects_injection_and_bad_shapes() {
        for bad in [
            "",
            "id; DROP TABLE users",
            "title--",
            "a b",
            "a`b",
            "1col",
            "na'me",
            "x)",
        ] {
            assert!(check_ident(bad).is_err(), "거부되어야 함: {bad:?}");
        }
    }

    #[test]
    fn builder_rejects_bad_identifiers_and_directions() {
        assert!(builder().where_eq("id; DROP TABLE x", 1).error.is_some());
        assert!(builder().order_by("id", "DESC; --").error.is_some());
        assert!(builder().order_by("bad col", "ASC").error.is_some());
        assert!(builder().order_by("id", "asc").error.is_none());
    }

    #[test]
    fn rejected_builder_never_reaches_the_database() {
        let mut b = builder().where_eq("id; DROP TABLE x", 1);
        assert!(b.take_error().is_err());
        assert!(b.take_error().is_ok(), "에러는 1회 소비");
    }

    fn pager(total_pages: u32, current: u32, query: &[(&str, &str)]) -> Pager {
        Pager {
            current_page: current,
            per_page: 10,
            total_items: u64::from(total_pages) * 10,
            total_pages,
            base_path: "/board".to_string(),
            query: query
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
        }
    }

    #[test]
    fn pager_links_empty_for_single_page() {
        assert_eq!(pager(1, 1, &[]).links(), "");
    }

    #[test]
    fn pager_links_escape_attribute_breaking_input() {
        let html = pager(3, 2, &[("q", r#""><script>alert(1)</script>&x=1"#)]).links();
        assert!(
            !html.contains("<script>"),
            "스크립트 태그가 그대로 나오면 안 된다"
        );
        assert!(
            !html.contains(r#"href="/board?q="><"#),
            "href 속성이 깨지면 안 된다"
        );
        assert!(html.contains("&amp;page=1"), "& 는 &amp; 로 이스케이프");
        assert!(!html.contains("&page="), "이스케이프되지 않은 & 금지");
    }

    #[test]
    fn pager_links_mark_current_and_disable_edges() {
        let first = pager(3, 1, &[]).links();
        assert!(first.contains(r#"page-item disabled"><span class="page-link">&laquo; 이전"#));
        assert!(first.contains(r#"page-item active"><span class="page-link">1<"#));
        let last = pager(3, 3, &[]).links();
        assert!(last.contains(r#"page-item disabled"><span class="page-link">다음"#));
    }

    /// `DateTime<Utc>` 조건이 DB 가 채운 `CURRENT_TIMESTAMP` 와 시간 순서로 비교되는지 본다.
    #[tokio::test]
    async fn datetime_filter_compares_with_database_timestamps() {
        let Some(db) = crate::testing::test_db().await else {
            return;
        };
        db.exec_script(crate::cli::STUB_USERS_UP).await;
        db.exec_script(
            "INSERT INTO users (name, email, password_hash) VALUES ('a', 'a@b.co', 'x')",
        )
        .await;
        let users = || ModelBuilder::<Row>::new("users");
        let now = chrono::Utc::now();
        let minute = chrono::Duration::minutes(1);
        let after = users().where_gt("created_at", now - minute);
        assert_eq!(after.count(&db.pool).await.unwrap(), 1);
        let before = users().where_lt("created_at", now - minute);
        assert_eq!(before.count(&db.pool).await.unwrap(), 0);
        let future = users().where_gt("created_at", now + minute);
        assert_eq!(future.count(&db.pool).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn case_insensitive_eq_matches_and_email_is_unique_ignoring_case() {
        let Some(db) = crate::testing::test_db().await else {
            return;
        };
        db.exec_script(crate::cli::STUB_USERS_UP).await;
        let sql = "INSERT INTO users (name, email, password_hash) VALUES ('a', ?, 'x')";
        let insert = |email: &'static str| dialect::query(sql).bind(email).execute(&db.pool);
        insert("User@Example.com").await.unwrap();
        assert!(insert("user@example.COM").await.is_err());
        let found = ModelBuilder::<Row>::new("users").where_eq_ci("email", "USER@example.com");
        assert_eq!(found.count(&db.pool).await.unwrap(), 1);
    }

    #[cfg(feature = "sqlite")]
    mod sqlite {
        use super::super::*;

        async fn pragma(db: &DbPool, sql: &'static str) -> String {
            let row = sqlx::query(sql).fetch_one(db).await.unwrap();
            use sqlx::Row;
            row.try_get_unchecked::<String, _>(0).unwrap()
        }

        #[tokio::test]
        async fn creates_file_and_folder_with_safe_defaults() {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("a/b/app.db");
            let db = connect(&format!("sqlite://{}", file.display()), 5)
                .await
                .unwrap();
            assert!(file.exists());
            assert_eq!(pragma(&db, "PRAGMA journal_mode").await, "wal");
            assert_eq!(pragma(&db, "PRAGMA foreign_keys").await, "1");
            assert_eq!(pragma(&db, "PRAGMA busy_timeout").await, "5000");
            db.close().await;
        }

        /// 비밀번호 해시와 세션이 들어 있어 다른 OS 사용자가 읽을 수 없어야 한다
        #[cfg(unix)]
        #[tokio::test]
        async fn created_folder_and_files_are_private() {
            use std::os::unix::fs::PermissionsExt;
            for params in ["", "?mode=rwc"] {
                let root = tempfile::tempdir().unwrap();
                let dir = root.path().join("storage");
                let url = format!("sqlite://{}/app.db{params}", dir.display());
                let db = connect(&url, 1).await.unwrap();
                sqlx::query("CREATE TABLE t (id INTEGER)")
                    .execute(&db)
                    .await
                    .unwrap();
                let mode = |p: std::path::PathBuf| {
                    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
                };
                for name in ["app.db", "app.db-wal", "app.db-shm"] {
                    assert_eq!(mode(dir.join(name)), 0o600, "{name}{params}");
                }
                assert_eq!(mode(dir), 0o700);
                db.close().await;
            }
        }

        #[tokio::test]
        async fn file_under_public_is_rejected() {
            let dir = format!("public/_db_test_{}", uuid::Uuid::new_v4());
            let url = format!("sqlite://{dir}/app.db");
            assert!(connect(&url, 1).await.is_err());
            assert!(!std::path::Path::new(&dir).exists());
        }

        #[tokio::test]
        async fn mode_parameter_is_respected() {
            let dir = tempfile::tempdir().unwrap();
            let url = format!("sqlite://{}/app.db", dir.path().display());
            assert!(connect(&format!("{url}?mode=rw"), 1).await.is_err());
            let db = connect(&url, 1).await.unwrap();
            db.close().await;
            let db = connect(&format!("{url}?mode=ro"), 1).await.unwrap();
            let write = sqlx::query("CREATE TABLE t (id INTEGER)")
                .execute(&db)
                .await;
            assert!(write.is_err());
            db.close().await;
        }

        #[tokio::test]
        async fn memory_database_ignores_connection_recycling() {
            let settings = PoolSettings {
                min_connections: 3,
                idle_timeout: Some(Duration::from_secs(1)),
                max_lifetime: Some(Duration::from_secs(1)),
                ..PoolSettings::new(10)
            };
            let db = connect_with("sqlite::memory:", settings).await.unwrap();
            assert_eq!(db.options().get_max_connections(), 1);
            assert_eq!(db.options().get_min_connections(), 1);
            assert_eq!(db.options().get_idle_timeout(), None);
            assert_eq!(db.options().get_max_lifetime(), None);
        }

        #[tokio::test]
        async fn memory_database_is_shared_by_concurrent_queries() {
            for url in ["sqlite::memory:", "sqlite://mem_test?mode=memory"] {
                let db = connect(url, 10).await.unwrap();
                sqlx::query("CREATE TABLE t (id INTEGER)")
                    .execute(&db)
                    .await
                    .unwrap();
                let tasks: Vec<_> = (0..20)
                    .map(|i| {
                        let db = db.clone();
                        tokio::spawn(async move {
                            sqlx::query("INSERT INTO t VALUES (?)")
                                .bind(i)
                                .execute(&db)
                                .await
                                .unwrap();
                        })
                    })
                    .collect();
                for task in tasks {
                    task.await.unwrap();
                }
                let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM t")
                    .fetch_one(&db)
                    .await
                    .unwrap();
                assert_eq!(count, 20);
            }
        }
    }
}
