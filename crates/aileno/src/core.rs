use crate::db::{DbPool, PoolSettings};
#[cfg(feature = "jwt")]
use crate::jwt::Claims;
use crate::{
    assets::{configure_jinja_loader, serve_public},
    cache::Cache,
    config::{secs_or_off, AppConfig, SessionDriver},
    cors::{build_cors_layer, ws_origin_allowed},
    csrf::{get_or_create_csrf_token, CsrfPending, CSRF_FIELD_NAME},
    force_https::force_https,
    observability::{healthz, readyz, request_log},
    pool_exhausted,
    rate_limit::client_ip,
    realtime::RealtimeHub,
    security_headers::{SecurityHeaders, SecurityHeadersSettings},
    server::{panic_response, serve_until, shutdown_signal},
    session_file::FileSessionStore,
    session_store::DbSessionStore,
    timeouts::{self, ActionLimit, BodyTimedOut, Timeouts},
    upload::UploadedFile,
    validation::Validator,
    worker::{spawn_worker, Job, JobQueue, Scheduler},
};
use async_trait::async_trait;
use axum::{
    body::to_bytes,
    extract::{
        ws::{WebSocket, WebSocketUpgrade},
        DefaultBodyLimit, FromRequest, FromRequestParts, Multipart, OriginalUri, Path, Query,
        Request, State,
    },
    http::{header, Extensions, HeaderMap, Method, StatusCode, Uri},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{delete, get, post, put},
    Router,
};
use minijinja::{value::Value, Environment};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, HashMap},
    fmt,
    future::Future,
    str::FromStr,
    sync::Arc,
};
use time::Duration;
use tower_http::catch_panic::CatchPanicLayer;
use tower_sessions::{
    cookie::SameSite, Expiry, MemoryStore, Session, SessionManagerLayer, SessionStore,
};

// ───────────────────────────── 에러 ─────────────────────────────

/// 컨트롤러 공통 에러. `?`로 대부분의 에러(sqlx, minijinja, io …)가 자동 변환된다.
#[non_exhaustive]
pub enum AppError {
    /// 500 — 상세 메시지는 개발 환경에서만 노출
    Message(String),
    /// 지정한 상태 코드로 응답. 예: `.ok_or((StatusCode::NOT_FOUND, "없음"))?`
    Status(StatusCode, String),
    /// 완성된 응답(리다이렉트 등)으로 조기 반환
    Response(Response),
}

impl AppError {
    pub fn msg(message: impl Into<String>) -> Self {
        Self::Message(message.into())
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Message(m) | Self::Status(_, m) => f.write_str(m),
            Self::Response(_) => f.write_str("(response)"),
        }
    }
}

impl fmt::Debug for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Message(m) => write!(f, "AppError::Message({m:?})"),
            Self::Status(code, m) => write!(f, "AppError::Status({code}, {m:?})"),
            Self::Response(_) => f.write_str("AppError::Response(..)"),
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        match self {
            Self::Message(m) => {
                tracing::error!(error = %m, "서버 오류");
                if AppConfig::get().is_dev() {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("Server Error: {m}"),
                    )
                        .into_response()
                } else {
                    (StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error").into_response()
                }
            }
            Self::Status(code, m) => (code, m).into_response(),
            Self::Response(r) => r,
        }
    }
}

macro_rules! app_error_from_display {
    ($($t:ty),* $(,)?) => {$(
        impl From<$t> for AppError {
            fn from(e: $t) -> Self { AppError::Message(e.to_string()) }
        }
    )*};
}
app_error_from_display!(
    String,
    &str,
    sqlx::migrate::MigrateError,
    minijinja::Error,
    std::io::Error,
    serde_json::Error,
    argon2::password_hash::Error,
    tower_sessions::session::Error,
    crate::cache::CacheError,
);
#[cfg(feature = "jwt")]
app_error_from_display!(jsonwebtoken::errors::Error);

impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> Self {
        if matches!(e, sqlx::Error::PoolTimedOut) {
            pool_exhausted::log();
            return Self::Status(
                StatusCode::SERVICE_UNAVAILABLE,
                pool_exhausted::MESSAGE.to_string(),
            );
        }
        Self::Message(e.to_string())
    }
}

impl From<Response> for AppError {
    fn from(r: Response) -> Self {
        Self::Response(r)
    }
}
impl From<(StatusCode, &str)> for AppError {
    fn from((code, m): (StatusCode, &str)) -> Self {
        Self::Status(code, m.to_string())
    }
}
impl From<(StatusCode, String)> for AppError {
    fn from((code, m): (StatusCode, String)) -> Self {
        Self::Status(code, m)
    }
}

pub type AppResult = Result<Response, AppError>;

// ───────────────────────────── 세션 ─────────────────────────────

/// 마지막 만료 갱신 시각(유닉스 초)을 담는 세션 키
const SESSION_TOUCHED_KEY: &str = "_touched_at";
/// 읽기만 하는 세션의 만료를 갱신(재저장)하는 최소 간격(초)
const SESSION_TOUCH_SECS: i64 = 60;

#[derive(Clone)]
pub struct AppSession {
    inner: Session,
}

impl AppSession {
    /// 필터 단위 테스트용 빈 세션 (`aileno-wasm` 등 외부 crate 테스트도 쓴다)
    #[doc(hidden)]
    pub fn for_test() -> Self {
        Self {
            inner: Session::new(None, Arc::new(MemoryStore::default()), None),
        }
    }

    pub async fn set<T: Serialize>(&self, key: &str, value: T) -> Result<(), AppError> {
        Ok(self.inner.insert(key, value).await?)
    }

    pub async fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        self.inner.get(key).await.unwrap_or(None)
    }

    pub async fn remove(&self, key: &str) -> Result<(), AppError> {
        self.inner.remove::<serde_json::Value>(key).await?;
        Ok(())
    }

    /// 비활동 만료(`OnInactivity`)는 저장할 때만 연장되므로, 읽기만 하는 요청도
    /// `SESSION_TOUCH_SECS`마다 한 번은 저장되게 한다.
    async fn touch(&self, now: i64) -> Result<(), AppError> {
        let last = self.get::<i64>(SESSION_TOUCHED_KEY).await;
        if last.is_none_or(|t| now - t >= SESSION_TOUCH_SECS) {
            self.set(SESSION_TOUCHED_KEY, now).await?;
        }
        Ok(())
    }

    /// 세션 ID 재발급 (로그인 직후 호출 — 세션 고정 공격 방어). 데이터는 유지된다.
    pub async fn regenerate(&self) -> Result<(), AppError> {
        Ok(self.inner.cycle_id().await?)
    }

    /// 세션 전체 파기 (로그아웃)
    pub async fn destroy(&self) {
        let _ = self.inner.flush().await;
    }

    /// 다음 1회 읽기까지만 유지되는 플래시 데이터
    pub async fn set_flashdata<T: Serialize>(&self, key: &str, value: T) -> Result<(), AppError> {
        self.set(&format!("_flash_{key}"), value).await
    }

    pub async fn get_flashdata<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        let key = format!("_flash_{key}");
        // remove 는 키가 없어도 세션을 "변경됨"으로 표시해 매 요청 저장이 일어난다. 있을 때만 지운다.
        self.inner.get_value(&key).await.unwrap_or(None)?;
        self.inner.remove::<T>(&key).await.unwrap_or(None)
    }
}

/// 만료 세션 정리: 10분마다 (`load`는 만료 세션을 이미 무시하므로 용량 관리 목적)
fn spawn_session_cleanup<F, Fut, E>(purge: F)
where
    F: Fn() -> Fut + Send + 'static,
    Fut: Future<Output = Result<u64, E>> + Send,
    E: fmt::Display + Send,
{
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(600));
        loop {
            tick.tick().await;
            match purge().await {
                Ok(0) => {}
                Ok(n) => tracing::info!(deleted = n, "만료 세션 삭제"),
                Err(e) => tracing::warn!(error = %e, "만료 세션 정리 실패"),
            }
        }
    });
}

// ───────────────────────────── 상태 ─────────────────────────────

#[derive(Clone)]
pub struct AppState {
    pub view_dir: String,
    pub db: DbPool,
    pub realtime: RealtimeHub,
    pub queue: JobQueue,
    pub cache: Cache,
}

/// 오버레이를 무시하는 기본 환경(폴백용). 바뀌지 않으므로 한 번만 만든다.
#[cfg(not(debug_assertions))]
static PROD_BASE_JINJA_ENV: std::sync::OnceLock<Environment<'static>> = std::sync::OnceLock::new();

#[cfg(not(debug_assertions))]
static PROD_JINJA_ENV: std::sync::RwLock<Option<(u64, Environment<'static>)>> =
    std::sync::RwLock::new(None);

impl AppState {
    /// 개발: 요청마다 디스크 로더 생성(수정 즉시 반영) / 운영: 1회 구성 후 캐시
    pub(crate) fn jinja_env(&self) -> Environment<'static> {
        #[cfg(debug_assertions)]
        {
            let mut env = Environment::new();
            configure_jinja_loader(&mut env, &self.view_dir, false);
            env
        }
        #[cfg(not(debug_assertions))]
        {
            let generation = crate::theme::generation();
            if let Some((g, env)) = PROD_JINJA_ENV
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
            {
                if *g == generation {
                    return env.clone();
                }
            }
            let mut env = Environment::new();
            configure_jinja_loader(&mut env, &self.view_dir, false);
            *PROD_JINJA_ENV.write().unwrap_or_else(|e| e.into_inner()) =
                Some((generation, env.clone()));
            env
        }
    }

    /// 테마 오버레이를 무시한 기본 환경. 테마 렌더가 실패했을 때 한 번 더 렌더하는 데 쓴다.
    pub(crate) fn base_jinja_env(&self) -> Environment<'static> {
        #[cfg(debug_assertions)]
        {
            let mut env = Environment::new();
            configure_jinja_loader(&mut env, &self.view_dir, true);
            env
        }
        #[cfg(not(debug_assertions))]
        {
            PROD_BASE_JINJA_ENV
                .get_or_init(|| {
                    let mut env = Environment::new();
                    configure_jinja_loader(&mut env, &self.view_dir, true);
                    env
                })
                .clone()
        }
    }
}

// ───────────────────────────── Ctx ─────────────────────────────

/// 통합 요청/응답 컨텍스트. 모든 컨트롤러 액션의 유일한 인자.
pub struct Ctx {
    pub state: AppState,
    pub db: DbPool,
    pub cache: Cache,
    /// 클라이언트 IP (`TRUST_PROXY=true`면 `X-Forwarded-For` 첫 값, 아니면 소켓 주소, 불명이면 "unknown")
    pub ip: String,
    pub method: Method,
    /// 그룹 접두사를 포함한 전체 경로
    pub path: String,
    pub referer: Option<String>,
    pub params: HashMap<String, String>,
    pub query: HashMap<String, String>,
    pub post_data: HashMap<String, String>,
    pub json_body: Option<serde_json::Value>,
    pub files: HashMap<String, Vec<UploadedFile>>,
    pub session: AppSession,
    #[cfg(feature = "jwt")]
    pub jwt_user: Option<Claims>,
    headers: HeaderMap,
    /// 뷰 렌더링용으로 요청 시작 시 미리 읽어 둔 값 (CSRF 토큰, 플래시, 검증 에러, 이전 입력)
    shared: ViewShared,
    action_limit: Option<std::time::Duration>,
}

#[derive(Default)]
struct ViewShared {
    csrf: String,
    errors: HashMap<String, String>,
    old: HashMap<String, String>,
    flash_success: Option<String>,
    flash_error: Option<String>,
}

impl Ctx {
    /// 요청 헤더 값(첫 번째). 이름은 대소문자를 가리지 않으며, 문자열이 아닌 값은 `None`.
    /// 클라이언트가 보낸 값은 위조할 수 있으므로 필터가 제거·설정한 헤더가 아니면 믿지 않는다.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }

    /// URL 쿼리스트링 값 (`?key=val`)
    pub fn get(&self, key: &str) -> Option<&String> {
        self.query.get(key)
    }

    /// 폼 본문 값 (urlencoded / multipart 텍스트 필드)
    pub fn post(&self, key: &str) -> Option<&String> {
        self.post_data.get(key)
    }

    /// POST 우선, 없으면 GET
    pub fn input(&self, key: &str) -> Option<&String> {
        self.post_data.get(key).or_else(|| self.query.get(key))
    }

    /// 라우트 경로 파라미터 (`/posts/:id` → `ctx.param("id")`)
    pub fn param(&self, key: &str) -> Option<&String> {
        self.params.get(key)
    }

    /// 경로 파라미터를 `T` 로 변환한다. 없거나 변환할 수 없으면 `error` 를 돌려준다.
    /// 예: `let id: i64 = ctx.param_or("id", (StatusCode::NOT_FOUND, "없음"))?;`
    pub fn param_or<T: FromStr>(
        &self,
        key: &str,
        error: impl Into<AppError>,
    ) -> Result<T, AppError> {
        self.param(key)
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| error.into())
    }

    pub fn file(&self, key: &str) -> Option<&UploadedFile> {
        self.files.get(key).and_then(|v| v.first())
    }

    pub fn files(&self, key: &str) -> Option<&Vec<UploadedFile>> {
        self.files.get(key)
    }

    // ── 검증 ──

    pub fn validate(&self, rules: &[(&str, &str)]) -> Result<(), HashMap<String, String>> {
        Validator::validate(&self.post_data, rules)
    }

    /// 실패 시 에러·이전 입력값을 플래시에 저장하고 이전 페이지로 리다이렉트(`?`로 조기 반환)
    pub async fn validate_or_back(&self, rules: &[(&str, &str)]) -> Result<(), AppError> {
        // DB 규칙(`unique`)까지 확인하는 비동기 경로. DB 오류는 500으로 전파(fail-closed)
        if let Err(errors) = Validator::validate_async(&self.post_data, rules, &self.db).await? {
            self.session.set_flashdata("_errors", &errors).await?;
            self.session
                .set_flashdata("_old_input", flashable_input(&self.post_data))
                .await?;
            return Err(AppError::Response(
                Redirect::to(self.back_url()).into_response(),
            ));
        }
        Ok(())
    }

    fn back_url(&self) -> &str {
        self.referer.as_deref().unwrap_or("/")
    }

    // ── 응답 ──

    /// MiniJinja 뷰 렌더링. `errors`, `old()`, `flash`, `csrf_field()`, `csrf_token()`, `app_name`, 앱이 `view_globals::set` 으로 등록한 전역 값이 자동 주입된다.
    pub fn view<S: Serialize>(&self, template: &str, data: S) -> AppResult {
        let sh = &self.shared;
        let (t1, t2) = (sh.csrf.clone(), sh.csrf.clone());
        let old = sh.old.clone();

        let mut vars: BTreeMap<String, Value> = BTreeMap::new();
        vars.insert(
            "app_name".into(),
            Value::from(AppConfig::get().app_name.clone()),
        );
        // 앱이 등록한 전역 값. 아래 프레임워크 값(errors·flash·csrf_*·old)이 이 값을 덮는다
        for (name, value) in crate::view_globals::all() {
            vars.insert(name, value);
        }
        vars.insert("errors".into(), Value::from_serialize(&sh.errors));
        vars.insert(
            "flash".into(),
            Value::from_serialize(json!({ "success": sh.flash_success, "error": sh.flash_error })),
        );
        vars.insert(
            "csrf_token".into(),
            Value::from_function(move || t1.clone()),
        );
        vars.insert(
            "csrf_field".into(),
            Value::from_function(move || {
                Value::from_safe_string(format!(
                    r#"<input type="hidden" name="{CSRF_FIELD_NAME}" value="{t2}">"#
                ))
            }),
        );
        // old('field', '기본값') — 검증 실패 직후 이전 입력값 복원 (자동 이스케이프 적용)
        vars.insert(
            "old".into(),
            Value::from_function(move |key: &str, default: Option<&str>| -> String {
                old.get(key)
                    .cloned()
                    .unwrap_or_else(|| default.unwrap_or("").to_string())
            }),
        );

        // 컨트롤러가 넘긴 데이터가 기본 변수를 덮어쓴다
        let user = Value::from_serialize(&data);
        if let Ok(keys) = user.try_iter() {
            for k in keys {
                if let (Some(name), Ok(v)) = (k.as_str(), user.get_item(&k)) {
                    vars.insert(name.to_string(), v);
                }
            }
        }

        let ctx_value = Value::from_serialize(&vars);
        let render = |env: Environment<'static>, stage: &str| -> Result<String, AppError> {
            let tmpl = env
                .get_template(template)
                .map_err(|e| AppError::msg(format!("템플릿 로드 실패 ({template}): {e}")))?;
            tmpl.render(&ctx_value).map_err(|e| {
                AppError::msg(format!("템플릿 렌더링 실패 ({template}, {stage}): {e:#}"))
            })
        };
        let rendered = match render(self.state.jinja_env(), "theme") {
            Ok(html) => html,
            // 잘못된 테마가 사이트 전체를 죽이지 않도록 오버레이 없이 한 번 더 렌더한다
            Err(e) if crate::theme::is_active() => {
                tracing::warn!(template, error = %e, "테마 렌더 실패: 기본 테마로 폴백");
                render(self.state.base_jinja_env(), "base")?
            }
            Err(e) => return Err(e),
        };
        Ok(Html(rendered).into_response())
    }

    pub fn redirect(&self, uri: &str) -> AppResult {
        Ok(Redirect::to(uri).into_response())
    }

    pub fn redirect_back(&self) -> AppResult {
        self.redirect(self.back_url())
    }

    /// 플래시 메시지를 남기고 이동한다(CI4 `redirect()->to()->with()` 대응).
    /// `key` 는 뷰의 `flash.success`·`flash.error` 에 맞춰 `"success"` 또는 `"error"` 를 쓴다.
    pub async fn redirect_with(
        &self,
        uri: &str,
        key: &str,
        message: impl Into<String>,
    ) -> AppResult {
        self.session.set_flashdata(key, message.into()).await?;
        self.redirect(uri)
    }

    /// 플래시 메시지를 남기고 이전 페이지로 이동한다(CI4 `redirect()->back()->with()` 대응).
    pub async fn redirect_back_with(&self, key: &str, message: impl Into<String>) -> AppResult {
        self.redirect_with(self.back_url(), key, message).await
    }

    pub fn json<S: Serialize>(&self, data: S) -> AppResult {
        Ok(axum::Json(data).into_response())
    }

    // ── REST API (CI4 APIResponseTrait 감성) ──

    /// JWT 인증된 사용자 ID (`JwtAuthFilter` 통과 시). `jwt` feature 를 끄면 항상 `None` 이다.
    pub fn auth_id(&self) -> Option<i64> {
        #[cfg(feature = "jwt")]
        let id = self.jwt_user.as_ref().map(|c| c.sub);
        #[cfg(not(feature = "jwt"))]
        let id = None;
        id
    }

    /// 현재 요청의 JWT를 만료 시각까지 폐기한다(API 로그아웃). `JwtAuthFilter::with_revocation`과 함께 쓴다.
    #[cfg(feature = "jwt")]
    pub async fn revoke_jwt(&self) -> Result<(), AppError> {
        if let Some(claims) = &self.jwt_user {
            crate::jwt::revoke_jwt(&self.cache, claims).await?;
        }
        Ok(())
    }

    /// JSON 본문을 구조체로 역직렬화
    pub fn json_input<T: DeserializeOwned>(&self) -> Result<T, AppError> {
        let body = self
            .json_body
            .clone()
            .ok_or((StatusCode::BAD_REQUEST, "JSON 본문이 필요합니다."))?;
        serde_json::from_value(body).map_err(|e| {
            AppError::Status(
                StatusCode::BAD_REQUEST,
                format!("잘못된 JSON 요청 형식: {e}"),
            )
        })
    }

    pub fn api_ok<S: Serialize>(&self, data: S, message: &str) -> AppResult {
        let body = json!({ "status": 200, "message": message, "data": data });
        Ok((StatusCode::OK, axum::Json(body)).into_response())
    }

    pub fn api_created<S: Serialize>(&self, data: S, message: &str) -> AppResult {
        let body = json!({ "status": 201, "message": message, "data": data });
        Ok((StatusCode::CREATED, axum::Json(body)).into_response())
    }

    pub fn api_fail(&self, status: StatusCode, message: &str) -> AppResult {
        let body = json!({
            "status": status.as_u16(),
            "error": status.canonical_reason().unwrap_or("Error"),
            "message": message,
        });
        Ok((status, axum::Json(body)).into_response())
    }

    pub fn api_validation_errors(&self, errors: HashMap<String, String>) -> AppResult {
        let body = json!({ "status": 422, "error": "Validation Error", "messages": errors });
        Ok((StatusCode::UNPROCESSABLE_ENTITY, axum::Json(body)).into_response())
    }

    // ── 실시간 · 큐 ──

    /// 연결된 모든 SSE/WS 클라이언트에 HTML 조각·텍스트 푸시
    pub fn broadcast(&self, event: &str, data: impl Into<String>) {
        self.state.realtime.publish_raw(event, data);
    }

    pub fn broadcast_json<S: Serialize>(&self, event: &str, payload: &S) {
        self.state.realtime.publish_json(event, payload);
    }

    /// SSE 스트림 응답 (`Some("chat")`이면 해당 이벤트만)
    pub fn sse(&self, filter_event: Option<&str>) -> AppResult {
        Ok(self
            .state
            .realtime
            .sse_stream(filter_event.map(str::to_string))
            .into_response())
    }

    /// 백그라운드 작업 큐에 투입 (즉시 반환)
    pub async fn dispatch<J: Job + Serialize + DeserializeOwned>(&self, job: J) {
        self.state.queue.dispatch(job).await;
    }
}

/// 그룹(nest) 안에서는 `uri`에서 접두사가 빠지므로 원본 경로를 쓴다.
pub(crate) fn full_path(extensions: &Extensions, uri: &Uri) -> String {
    extensions
        .get::<OriginalUri>()
        .map_or(uri, |original| &original.0)
        .path()
        .to_string()
}

/// 무상태 API 경로인지. 반드시 `full_path`로 얻은 전체 경로를 넘긴다.
pub(crate) fn is_api_path(path: &str) -> bool {
    path == "/api" || path.starts_with("/api/")
}

/// 이전 입력으로 세션에 남겨도 되는 값만 고른다. 비밀번호·토큰류는 평문으로 저장되지 않게 뺀다.
fn flashable_input(post: &HashMap<String, String>) -> HashMap<&str, &str> {
    const SENSITIVE: [&str; 5] = ["password", "passwd", "pwd", "secret", "token"];
    post.iter()
        .filter(|(key, _)| {
            let key = key.to_lowercase();
            !SENSITIVE.iter().any(|word| key.contains(word))
        })
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect()
}

#[async_trait]
impl FromRequest<AppState> for Ctx {
    type Rejection = Response;

    async fn from_request(req: Request, state: &AppState) -> Result<Self, Self::Rejection> {
        let (mut parts, body) = req.into_parts();

        let session = Session::from_request_parts(&mut parts, state)
            .await
            .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "세션 초기화 오류").into_response())?;

        let method = parts.method.clone();
        let headers = parts.headers.clone();
        let path = full_path(&parts.extensions, &parts.uri);
        let ip = client_ip(
            &parts.headers,
            &parts.extensions,
            AppConfig::get().trust_proxy,
        );
        let referer = parts
            .headers
            .get(header::REFERER)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let content_type = parts
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();

        let params = Path::<HashMap<String, String>>::from_request_parts(&mut parts, state)
            .await
            .map(|p| p.0)
            .unwrap_or_default();
        let query = Query::<HashMap<String, String>>::try_from_uri(&parts.uri)
            .map(|q| q.0)
            .unwrap_or_default();
        #[cfg(feature = "jwt")]
        let jwt_user = parts.extensions.remove::<Claims>();
        let csrf_pending = parts.extensions.remove::<CsrfPending>();
        let body_timed_out = parts.extensions.remove::<BodyTimedOut>();
        let action_limit = parts.extensions.remove::<ActionLimit>().map(|l| l.0);
        let is_ws = parts.extensions.remove::<WsRequest>().is_some();

        let mut post_data = HashMap::new();
        let mut files: HashMap<String, Vec<UploadedFile>> = HashMap::new();
        let mut json_body = None;
        let limit = AppConfig::get().max_body_mb * 1024 * 1024;

        if !matches!(method, Method::GET | Method::HEAD | Method::OPTIONS) {
            if content_type.starts_with("multipart/form-data") {
                let req = Request::from_parts(parts, body);
                let mut multipart = Multipart::from_request(req, state)
                    .await
                    .map_err(|e| e.into_response())?;
                while let Ok(Some(field)) = multipart.next_field().await {
                    let Some(name) = field.name().map(str::to_string).filter(|n| !n.is_empty())
                    else {
                        continue;
                    };
                    if let Some(filename) = field.file_name().map(str::to_string) {
                        if filename.is_empty() {
                            continue; // 선택하지 않은 파일 입력
                        }
                        let content_type = field
                            .content_type()
                            .unwrap_or("application/octet-stream")
                            .to_string();
                        let bytes = field.bytes().await.map_err(|e| e.into_response())?;
                        files.entry(name).or_default().push(UploadedFile {
                            filename,
                            content_type,
                            bytes,
                        });
                    } else if let Ok(text) = field.text().await {
                        post_data.insert(name, text);
                    }
                }
            } else {
                let bytes = to_bytes(body, limit).await.map_err(|_| {
                    (StatusCode::PAYLOAD_TOO_LARGE, "요청 본문이 너무 큽니다.").into_response()
                })?;
                if content_type.starts_with("application/json") {
                    json_body = serde_json::from_slice(&bytes).ok();
                } else if content_type.starts_with("application/x-www-form-urlencoded") {
                    post_data = serde_urlencoded::from_bytes(&bytes).unwrap_or_default();
                }
            }
        }

        // 멀티파트 해석은 중간에 끊긴 본문도 정상 종료로 본다. 반쪽 폼으로 액션을 실행하지 않는다
        if body_timed_out.is_some_and(|t| t.get()) {
            return Err(timeouts::body_timeout_response());
        }

        // 폼 본문 기반 CSRF 검증 (CsrfFilter가 표식을 남긴 요청만)
        if let Some(CsrfPending(expected)) = csrf_pending {
            if post_data.get(CSRF_FIELD_NAME) != Some(&expected) {
                return Err(
                    (StatusCode::FORBIDDEN, "유효하지 않은 CSRF 토큰입니다.").into_response()
                );
            }
        }

        let session = AppSession { inner: session };
        // 세션 기반 웹 요청만: CSRF 토큰 준비. GET 요청에서만 플래시를 소비(리다이렉트 사이에 소실 방지)
        let mut shared = ViewShared::default();
        if is_ws {
            // 화면이 없으므로 CSRF·플래시는 건드리지 않는다. 세션은 지금 읽어 연결 시점 값으로 고정한다
            let _ = session.get::<i64>(SESSION_TOUCHED_KEY).await;
        } else if !is_api_path(&path) {
            shared.csrf = get_or_create_csrf_token(&session).await;
            if let Err(e) = session.touch(chrono::Utc::now().timestamp()).await {
                tracing::warn!(error = %e, "세션 만료 갱신 실패");
            }
            if method == Method::GET {
                shared.errors = session.get_flashdata("_errors").await.unwrap_or_default();
                shared.old = session
                    .get_flashdata("_old_input")
                    .await
                    .unwrap_or_default();
                shared.flash_success = session.get_flashdata("success").await;
                shared.flash_error = session.get_flashdata("error").await;
            }
        }

        // 세션을 읽지 못한 채 액션을 실행하지 않는다
        if pool_exhausted::session_unavailable() {
            return Err(pool_exhausted::response());
        }

        Ok(Ctx {
            state: state.clone(),
            db: state.db.clone(),
            cache: state.cache.clone(),
            ip,
            method,
            path,
            referer,
            params,
            query,
            post_data,
            json_body,
            files,
            session,
            #[cfg(feature = "jwt")]
            jwt_user,
            headers,
            shared,
            action_limit,
        })
    }
}

// ───────────────────────────── 필터 ─────────────────────────────

pub type BoxedFilter = Arc<dyn Filter>;

/// 미들웨어(필터). `Default`를 구현하면 `MyFilter::boxed()`로 라우트에 바인딩할 수 있다.
#[async_trait]
pub trait Filter: Send + Sync + 'static {
    /// 핸들러 실행 전. `Err(Response)`면 그 응답으로 즉시 종료한다.
    async fn before(&self, _req: &mut Request, _session: &AppSession) -> Result<(), Response> {
        Ok(())
    }

    /// 핸들러 실행 후
    async fn after(&self, _res: &mut Response) {}

    /// 라우트 목록(`cargo spark routes`)에 표시할 이름. 기본값은 타입 이름.
    fn name(&self) -> &'static str {
        let full = std::any::type_name::<Self>();
        let base = full.split('<').next().unwrap_or(full);
        base.rsplit("::").next().unwrap_or(base)
    }

    fn boxed() -> BoxedFilter
    where
        Self: Sized + Default,
    {
        Arc::new(Self::default())
    }
}

/// 필터 목록을 라우터에 적용한다. 배열의 첫 필터가 가장 먼저 실행된다.
fn apply_filters(router: Router<AppState>, filters: &[BoxedFilter]) -> Router<AppState> {
    filters.iter().rev().fold(router, |router, filter| {
        let filter = filter.clone();
        router.layer(middleware::from_fn(
            move |session: Session, mut req: Request, next: Next| {
                let filter = filter.clone();
                async move {
                    let session = AppSession { inner: session };
                    if let Err(early) = filter.before(&mut req, &session).await {
                        return early;
                    }
                    let mut res = next.run(req).await;
                    filter.after(&mut res).await;
                    res
                }
            },
        ))
    })
}

// ───────────────────────────── App ─────────────────────────────

/// 등록된 라우트 한 건. `filters`는 실행 순서(전역 → 바깥 그룹 → 안쪽 그룹).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct RouteInfo {
    pub method: &'static str,
    pub path: String,
    pub filters: Vec<&'static str>,
}

fn filter_names(filters: &[BoxedFilter]) -> Vec<&'static str> {
    filters.iter().map(|f| f.name()).collect()
}

/// WebSocket 수신 크기 한도(바이트). [`App::ws_with_limits`] 에 넘긴다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WsLimits {
    /// 메시지 하나의 최대 크기. 여러 프레임으로 나뉜 메시지는 합친 크기로 센다.
    pub max_message_size: usize,
    /// 프레임 하나의 최대 크기
    pub max_frame_size: usize,
}

impl WsLimits {
    /// 메시지와 프레임에 같은 한도를 건다.
    pub const fn new(max_bytes: usize) -> Self {
        Self {
            max_message_size: max_bytes,
            max_frame_size: max_bytes,
        }
    }

    fn apply(self, ws: WebSocketUpgrade) -> WebSocketUpgrade {
        ws.max_message_size(self.max_message_size)
            .max_frame_size(self.max_frame_size)
    }
}

/// `App::ws_with_ctx` 가 업그레이드 요청에 남기는 표식. `Ctx` 를 만들 때 세션을 바꾸지 않게 한다.
#[derive(Clone)]
struct WsRequest;

pub struct App {
    routes: Vec<RouteInfo>,
    router: Router<AppState>,
    state: AppState,
    global_filters: Vec<BoxedFilter>,
}

/// 액션에 `REQUEST_TIMEOUT_SECS` 를 적용한다. `Ctx`를 만든 뒤라 본문 수신 시간은 들어가지 않는다.
fn limited<F, Fut>(
    handler: F,
) -> impl Fn(Ctx) -> std::pin::Pin<Box<dyn Future<Output = AppResult> + Send>>
       + Clone
       + Send
       + Sync
       + 'static
where
    F: Fn(Ctx) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = AppResult> + Send + 'static,
{
    move |ctx: Ctx| {
        let limit = ctx.action_limit;
        Box::pin(timeouts::run_action(handler(ctx), limit))
    }
}

impl App {
    pub async fn from_config(config: &AppConfig) -> Result<Self, sqlx::Error> {
        let url = config.require_database_url();
        let db = crate::db::connect_with(url, PoolSettings::from_config(config)).await?;

        if config.auto_migrate {
            tracing::info!("AUTO_MIGRATE: 마이그레이션 적용 중");
            crate::resources::migrator().run(&db).await?;
        }

        let cache = Cache::from_config(config)
            .await
            .map_err(|e| sqlx::Error::Configuration(e.to_string().into()))?;
        tracing::info!(driver = ?config.cache_driver, "캐시 초기화");

        Ok(Self::with_pool(config, db).cache(cache))
    }

    /// 현재 캐시 핸들(`RateLimitFilter` 등 캐시를 쓰는 필터 생성용).
    pub fn cache_handle(&self) -> Cache {
        self.state.cache.clone()
    }

    /// 현재 DB 풀 핸들(DB 조회가 필요한 필터 생성용. `Filter::before` 는 풀을 받지 못한다).
    pub fn db_handle(&self) -> DbPool {
        self.state.db.clone()
    }

    /// 캐시 저장소를 교체한다(기본: 메모리).
    pub fn cache(mut self, cache: Cache) -> Self {
        self.state.cache = cache;
        self
    }

    /// 이미 만들어 둔 커넥션 풀로 앱을 구성한다(마이그레이션 없음). 통합 테스트가 격리된 DB를 주입할 때 쓴다.
    /// 큐 워커는 최종 라우터를 만들 때(`into_router*`/`run`) 가동되므로, 그 전에 `register_job`을 마칠 수 있다.
    pub fn with_pool(config: &AppConfig, db: DbPool) -> Self {
        let queue = JobQueue::new(db.clone());
        let state = AppState {
            view_dir: config.view_dir.clone(),
            db,
            realtime: RealtimeHub::new(1024),
            queue,
            cache: Cache::memory(),
        };
        let router = Router::new().route("/public/*path", get(serve_public));

        Self {
            routes: Vec::new(),
            router,
            state,
            global_filters: Vec::new(),
        }
        .record("GET", "/public/*path")
    }

    fn record(mut self, method: &'static str, path: &str) -> Self {
        self.routes.push(RouteInfo {
            method,
            path: path.to_string(),
            filters: Vec::new(),
        });
        self
    }

    /// 등록 순서대로의 라우트 목록. 전역 필터를 반영하고, 필터 밖의 헬스체크를 덧붙인다.
    pub fn route_list(&self) -> Vec<RouteInfo> {
        let global = filter_names(&self.global_filters);
        let mut routes = self.routes.clone();
        for route in &mut routes {
            route.filters.splice(0..0, global.iter().copied());
        }
        for path in ["/healthz", "/readyz"] {
            routes.push(RouteInfo {
                method: "GET",
                path: path.to_string(),
                filters: Vec::new(),
            });
        }
        routes
    }

    /// 영속 큐 핸들(테스트·부팅 코드에서 직접 투입할 때).
    pub(crate) fn queue_handle(&self) -> JobQueue {
        self.state.queue.clone()
    }

    /// 작업 종류를 등록한다. 재시작 후 큐에 남은 작업을 역직렬화해 실행하려면 부팅 시 반드시 호출한다.
    pub fn register_job<J: Job + DeserializeOwned>(self) -> Self {
        self.state.queue.register::<J>();
        self
    }

    /// 템플릿 디렉터리를 바꾼다(테스트용 임시 뷰 등).
    pub fn view_dir(mut self, dir: impl Into<String>) -> Self {
        self.state.view_dir = dir.into();
        self
    }

    pub fn get<F, Fut>(mut self, path: &str, handler: F) -> Self
    where
        F: Fn(Ctx) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = AppResult> + Send + 'static,
    {
        self.router = self.router.route(path, get(limited(handler)));
        self.record("GET", path)
    }

    pub fn post<F, Fut>(mut self, path: &str, handler: F) -> Self
    where
        F: Fn(Ctx) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = AppResult> + Send + 'static,
    {
        self.router = self.router.route(path, post(limited(handler)));
        self.record("POST", path)
    }

    pub fn put<F, Fut>(mut self, path: &str, handler: F) -> Self
    where
        F: Fn(Ctx) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = AppResult> + Send + 'static,
    {
        self.router = self.router.route(path, put(limited(handler)));
        self.record("PUT", path)
    }

    pub fn delete<F, Fut>(mut self, path: &str, handler: F) -> Self
    where
        F: Fn(Ctx) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = AppResult> + Send + 'static,
    {
        self.router = self.router.route(path, delete(limited(handler)));
        self.record("DELETE", path)
    }

    /// WebSocket 라우트 (양방향 실시간). 크기 한도는 axum 기본값(메시지 64MB, 프레임 16MB)이다.
    /// 외부에 공개하는 라우트는 [`App::ws_with_limits`] 로 한도를 낮춘다.
    pub fn ws<F, Fut>(self, path: &str, handler: F) -> Self
    where
        F: Fn(WebSocket, AppState) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.ws_route(path, None, handler)
    }

    /// 수신 크기 한도를 지정한 WebSocket 라우트.
    ///
    /// 한도를 넘는 메시지는 핸들러에 전달되지 않는다. `socket.recv()` 가 `Some(Err(_))` 를
    /// 반환하므로 핸들러는 이때 루프를 끝내야 한다. 클라이언트에 별도 안내는 보내지 않는다.
    ///
    /// 예: `app.ws_with_limits("/ws", WsLimits::new(64 * 1024), |socket, state| async move { .. })`
    pub fn ws_with_limits<F, Fut>(self, path: &str, limits: WsLimits, handler: F) -> Self
    where
        F: Fn(WebSocket, AppState) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.ws_route(path, Some(limits), handler)
    }

    fn ws_route<F, Fut>(mut self, path: &str, limits: Option<WsLimits>, handler: F) -> Self
    where
        F: Fn(WebSocket, AppState) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.router = self.router.route(
            path,
            get(
                move |ws: WebSocketUpgrade, State(state): State<AppState>| async move {
                    let ws = match limits {
                        Some(l) => l.apply(ws),
                        None => ws,
                    };
                    ws.on_upgrade(move |socket| handler(socket, state))
                },
            ),
        );
        self.record("WS", path)
    }

    /// 핸들러가 [`Ctx`](헤더·쿠키 세션·IP·경로 파라미터)를 받는 WebSocket 라우트.
    ///
    /// - 다른 사이트에서 연 연결은 403 으로 거부한다. `Origin` 이 `Host` 와 같거나
    ///   `CORS_CREDENTIALS=true` 일 때 `CORS_ORIGINS` 에 적힌 출처여야 한다. `Origin` 이 없는
    ///   요청(브라우저가 아닌 클라이언트)은 통과한다.
    /// - 세션은 연결 시점의 값이다. 이후 로그아웃해도 연결은 끊기지 않고, 핸들러에서 바꾼 세션
    ///   값은 저장되지 않는다.
    /// - 연결 자체는 플래시를 소비하거나 새 세션을 만들지 않는다.
    ///
    /// 예: `app.ws_with_ctx("/ws/:room", WsLimits::new(64 * 1024), |socket, ctx| async move { .. })`
    pub fn ws_with_ctx<F, Fut>(mut self, path: &str, limits: WsLimits, handler: F) -> Self
    where
        F: Fn(WebSocket, Ctx) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.router = self.router.route(
            path,
            get(
                move |ws: WebSocketUpgrade, State(state): State<AppState>, mut req: Request| async move {
                    let config = AppConfig::get();
                    if !ws_origin_allowed(
                        req.headers(),
                        &config.cors_origins,
                        config.cors_credentials,
                    ) {
                        tracing::warn!("다른 출처의 WebSocket 연결 거부");
                        return (StatusCode::FORBIDDEN, "허용되지 않은 출처입니다.").into_response();
                    }
                    req.extensions_mut().insert(WsRequest);
                    let ctx = match Ctx::from_request(req, &state).await {
                        Ok(ctx) => ctx,
                        Err(rejection) => return rejection,
                    };
                    limits
                        .apply(ws)
                        .on_upgrade(move |socket| handler(socket, ctx))
                },
            ),
        );
        self.record("WS", path)
    }

    /// 모든 라우트에 적용되는 필터. 등록 순서와 무관하게 전체 라우트를 감싼다.
    pub fn global_filter(mut self, filter: BoxedFilter) -> Self {
        self.global_filters.push(filter);
        self
    }

    /// 접두사 + 필터 그룹. 예: `app.group("/posts", &[AuthFilter::boxed()], |g| g.get("/create", ..))`
    pub fn group<F>(mut self, prefix: &str, filters: &[BoxedFilter], routes: F) -> Self
    where
        F: FnOnce(App) -> App,
    {
        let sub = routes(App {
            routes: Vec::new(),
            router: Router::new(),
            state: self.state.clone(),
            global_filters: Vec::new(),
        });
        self.router = self.router.nest(prefix, apply_filters(sub.router, filters));
        let names = filter_names(filters);
        for mut route in sub.routes {
            // axum nest 규칙: 그룹 안의 "/"는 접두사 자체와 매칭된다
            route.path = match route.path.as_str() {
                "/" => prefix.to_string(),
                path => format!("{}{path}", prefix.trim_end_matches('/')),
            };
            route.filters.splice(0..0, names.iter().copied());
            self.routes.push(route);
        }
        self
    }

    /// 크론 스케줄러 가동
    pub fn with_scheduler(self, scheduler: Scheduler) -> Self {
        scheduler.start(self.state.clone());
        self
    }

    /// 메모리 세션 저장소로 최종 라우터를 만든다. 통합 테스트가 사용한다.
    pub fn into_router(self) -> Router {
        self.into_router_with_store(MemoryStore::default())
    }

    /// 전역 필터·본문 제한·세션 레이어(지정한 저장소)까지 적용한 최종 라우터.
    pub(crate) fn into_router_with_store<S: SessionStore + Clone>(self, store: S) -> Router {
        self.into_router_with(store, Timeouts::from_config(AppConfig::get()))
    }

    pub(crate) fn into_router_with<S: SessionStore + Clone>(
        self,
        store: S,
        timeouts: Timeouts,
    ) -> Router {
        let config = AppConfig::get();
        let log_patterns: Arc<Vec<String>> = Arc::new(
            self.route_list()
                .into_iter()
                .map(|r| r.path)
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect(),
        );
        // 등록(register_job)이 끝난 뒤에 워커를 가동해야 재시작 직후 작업이 미등록으로 실패하지 않는다
        spawn_worker(self.state.queue.clone(), self.state.clone());
        let session_layer = SessionManagerLayer::new(store)
            .with_secure(config.session_secure)
            // 쿠키 속성을 기본값에 맡기지 않고 명시한다: JS에서 못 읽게(HttpOnly), SameSite는 설정(기본 Strict)
            .with_http_only(true)
            .with_same_site(if config.session_same_site_lax {
                SameSite::Lax
            } else {
                SameSite::Strict
            })
            .with_expiry(Expiry::OnInactivity(Duration::hours(
                config.session_lifetime_hours,
            )));

        // 세션 레이어가 가장 바깥이어야 필터/핸들러에서 세션을 읽을 수 있다
        let app = apply_filters(self.router, &self.global_filters)
            .layer(DefaultBodyLimit::max(config.max_body_mb * 1024 * 1024))
            .layer(middleware::from_fn_with_state(timeouts, timeouts::guard))
            .layer(session_layer)
            .layer(middleware::from_fn(pool_exhausted::guard))
            // 패닉은 연결을 끊는 대신 500으로 바꾼다. 세션 바깥이라 중단된 요청의 세션 변경은 저장되지 않고,
            // CORS·보안 헤더·요청 로그보다 안쪽이라 500 응답에도 그대로 적용된다.
            .layer(CatchPanicLayer::custom(panic_response));

        // CORS는 필터·세션 바깥에 둔다: preflight(OPTIONS)가 CSRF/rate limit에 막히지 않도록.
        // 설정 검증은 AppConfig::init에서 끝났으므로 여기서는 실패하지 않는다.
        let app = match build_cors_layer(
            &config.cors_origins,
            config.cors_credentials,
            config.cors_max_age_secs,
        ) {
            Ok(Some(cors)) => app.layer(cors),
            _ => app,
        }
        .with_state(self.state.clone());

        // 헬스체크는 전역 필터(CSRF 등)·세션 밖에 둔다: 프로브가 세션/쿠키를 만들지 않도록.
        let health = Router::new()
            .route("/healthz", get(healthz))
            .route("/readyz", get(readyz))
            .with_state(self.state);

        // 보안 헤더는 헬스체크·정적 파일·에러 응답까지 전부 덮도록 가장 바깥에 둔다.
        // 설정 검증은 AppConfig::init에서 끝났으므로 여기서는 실패하지 않는다.
        let security = SecurityHeaders::build(&SecurityHeadersSettings {
            enabled: config.security_headers,
            frame_options: config.security_frame_options.clone(),
            hsts_max_age_secs: config.security_hsts_max_age_secs,
            csp: config.security_csp.clone(),
            csp_report_only: config.security_csp_report_only,
        })
        .unwrap_or_else(|_| SecurityHeaders::disabled());

        let app = app.merge(health);

        // https 리다이렉트는 보안 헤더보다 안쪽: 리다이렉트·400 같은 조기 응답에도 보안 헤더가 붙도록
        // 보안 헤더 레이어를 더 바깥에 둔다(axum은 나중에 건 레이어가 바깥).
        let app = if config.force_https {
            let hosts = Arc::new(config.force_https_hosts.clone());
            app.layer(middleware::from_fn(move |req, next| {
                force_https(hosts.clone(), req, next)
            }))
        } else {
            app
        };
        let app = app.layer(middleware::from_fn(move |req, next| {
            security.clone().apply(req, next)
        }));
        // 요청 로그 path는 원문 대신 등록된 라우트 패턴으로 기록한다(URL 속 토큰 등 비밀 보호)
        app.layer(middleware::from_fn(move |req, next| {
            request_log(log_patterns.clone(), req, next)
        }))
    }

    pub async fn run(self, addr: &str) {
        let config = AppConfig::get();
        let realtime = self.state.realtime.clone();
        let background = self.state.queue.background();

        let app = match config.session_driver {
            SessionDriver::Memory => {
                tracing::info!("세션 저장소: memory (재시작 시 초기화, 단일 인스턴스 전용)");
                self.into_router_with_store(MemoryStore::default())
            }
            SessionDriver::Mysql => {
                let store = DbSessionStore::new(self.state.db.clone());
                if let Err(e) = store.ensure_table().await {
                    tracing::error!(error = %e, "sessions 테이블 준비 실패");
                    std::process::exit(1);
                }
                tracing::info!("세션 저장소: database (sessions 테이블)");
                let cleanup = store.clone();
                spawn_session_cleanup(move || {
                    let store = cleanup.clone();
                    async move { store.delete_expired().await }
                });
                self.into_router_with_store(store)
            }
            #[cfg(not(feature = "redis"))]
            SessionDriver::Redis => {
                tracing::error!("SESSION_DRIVER=redis: {}", crate::config::REDIS_FEATURE_OFF);
                std::process::exit(1);
            }
            #[cfg(feature = "redis")]
            SessionDriver::Redis => {
                let store = match crate::session_redis::RedisSessionStore::connect(
                    &config.redis_url,
                    &config.cache_prefix,
                )
                .await
                {
                    Ok(store) => store,
                    Err(e) => {
                        tracing::error!(error = %e, "Redis 세션 저장소 연결 실패");
                        std::process::exit(1);
                    }
                };
                tracing::info!("세션 저장소: redis");
                self.into_router_with_store(store)
            }
            SessionDriver::File => {
                let store = match FileSessionStore::open(&config.session_file_path) {
                    Ok(store) => store,
                    Err(e) => {
                        tracing::error!(error = %e, "세션 디렉터리 준비 실패");
                        std::process::exit(1);
                    }
                };
                tracing::info!("세션 저장소: file (단일 서버 전용)");
                let cleanup = store.clone();
                spawn_session_cleanup(move || {
                    let store = cleanup.clone();
                    async move { store.delete_expired().await }
                });
                self.into_router_with_store(store)
            }
        };

        let listener = match tokio::net::TcpListener::bind(addr).await {
            Ok(l) => l,
            Err(e) => {
                tracing::error!(%addr, error = %e, "바인딩 실패");
                std::process::exit(1);
            }
        };
        tracing::info!(
            env = %config.app_env,
            name = %config.app_name,
            "서버 시작: http://{addr}"
        );
        let grace = std::time::Duration::from_secs(config.shutdown_timeout_secs);
        if let Err(e) = serve_until(
            listener,
            app,
            realtime,
            background,
            grace,
            secs_or_off(config.header_timeout_secs),
            shutdown_signal(),
        )
        .await
        {
            tracing::error!(error = %e, "서버 오류");
        }
    }
}

#[cfg(test)]
mod route_list_tests {
    use super::*;

    #[derive(Default)]
    struct Outer;
    impl Filter for Outer {}
    #[derive(Default)]
    struct Inner;
    impl Filter for Inner {}
    #[derive(Default)]
    struct Global;
    impl Filter for Global {}

    async fn page(ctx: Ctx) -> AppResult {
        ctx.redirect("/")
    }

    #[tokio::test]
    async fn lists_routes_with_prefixes_and_filters_in_run_order() {
        let db = DbPool::connect_lazy(&crate::dialect::dummy_url("unused")).unwrap();
        let app = App::with_pool(AppConfig::init(), db)
            .get("/", page)
            .group("/admin", &[Outer::boxed()], |g| {
                g.get("/", page)
                    .group("/users", &[Inner::boxed()], |g| g.delete("/:id", page))
            })
            // 라우트 뒤에 등록해도 전역 필터는 전체에 적용된다
            .global_filter(Global::boxed());

        let routes: Vec<(&str, String, Vec<&str>)> = app
            .route_list()
            .into_iter()
            .map(|r| (r.method, r.path, r.filters))
            .collect();
        let expected: Vec<(&str, String, Vec<&str>)> = vec![
            ("GET", "/public/*path".into(), vec!["Global"]),
            ("GET", "/".into(), vec!["Global"]),
            ("GET", "/admin".into(), vec!["Global", "Outer"]),
            (
                "DELETE",
                "/admin/users/:id".into(),
                vec!["Global", "Outer", "Inner"],
            ),
            ("GET", "/healthz".into(), vec![]),
            ("GET", "/readyz".into(), vec![]),
        ];
        assert_eq!(routes, expected);
    }
}

#[cfg(test)]
mod session_write_tests {
    use super::*;

    /// 저장소에 이미 있는 세션을 새 요청이 읽는 상황을 만든다.
    async fn returning_session(key: &str, value: &str) -> AppSession {
        let store = Arc::new(MemoryStore::default());
        let first = Session::new(None, store.clone(), None);
        first.insert(key, value).await.unwrap();
        first.save().await.unwrap();
        AppSession {
            inner: Session::new(first.id(), store, None),
        }
    }

    #[tokio::test]
    async fn missing_flashdata_does_not_modify_session() {
        let session = returning_session("user_id", "1").await;
        assert_eq!(session.get_flashdata::<String>("success").await, None);
        assert!(!session.inner.is_modified());
    }

    #[tokio::test]
    async fn present_flashdata_is_consumed_and_saved() {
        let session = returning_session("_flash_success", "저장").await;
        assert_eq!(
            session.get_flashdata::<String>("success").await.as_deref(),
            Some("저장")
        );
        assert!(session.inner.is_modified());
        assert_eq!(session.get_flashdata::<String>("success").await, None);
    }

    #[tokio::test]
    async fn touch_saves_only_when_interval_passed() {
        let session = returning_session("user_id", "1").await;
        // 기록이 없으면 저장
        session.touch(1_000).await.unwrap();
        assert!(session.inner.is_modified());

        let session = returning_session_touched(1_000).await;
        session.touch(1_000 + SESSION_TOUCH_SECS - 1).await.unwrap();
        assert!(!session.inner.is_modified());

        session.touch(1_000 + SESSION_TOUCH_SECS).await.unwrap();
        assert!(session.inner.is_modified());
    }

    async fn returning_session_touched(at: i64) -> AppSession {
        let store = Arc::new(MemoryStore::default());
        let first = Session::new(None, store.clone(), None);
        first.insert(SESSION_TOUCHED_KEY, at).await.unwrap();
        first.save().await.unwrap();
        AppSession {
            inner: Session::new(first.id(), store, None),
        }
    }
}

#[cfg(test)]
mod request_safety_tests {
    use super::*;
    use crate::csrf::CsrfFilter;
    use axum::body::{to_bytes, Body};
    use tower::ServiceExt;

    async fn path_page(ctx: Ctx) -> AppResult {
        Ok(ctx.path.clone().into_response())
    }

    async fn register(ctx: Ctx) -> AppResult {
        ctx.validate_or_back(&[("email", "required|valid_email")])
            .await?;
        ctx.redirect("/")
    }

    async fn old_input(ctx: Ctx) -> AppResult {
        Ok(axum::Json(ctx.shared.old.clone()).into_response())
    }

    fn router() -> Router {
        let db = DbPool::connect_lazy(&crate::dialect::dummy_url("unused")).unwrap();
        App::with_pool(AppConfig::init(), db)
            .get("/old", old_input)
            .post("/register", register)
            .group("/api/v1", &[CsrfFilter::boxed()], |g| {
                g.get("/x", path_page).post("/x", path_page)
            })
            .group("/admin", &[CsrfFilter::boxed()], |g| {
                g.post("/api/x", path_page)
            })
            .into_router()
    }

    async fn send(app: &Router, req: Request) -> (Response, String) {
        let (parts, body) = app.clone().oneshot(req).await.unwrap().into_parts();
        let body = to_bytes(body, 64 * 1024).await.unwrap();
        let text = String::from_utf8_lossy(&body).into_owned();
        (Response::from_parts(parts, Body::empty()), text)
    }

    #[tokio::test]
    async fn api_group_stays_stateless_and_sees_full_path() {
        let req = Request::get("/api/v1/x").body(Body::empty()).unwrap();
        let (res, body) = send(&router(), req).await;
        assert_eq!(body, "/api/v1/x");
        assert!(!res.headers().contains_key(header::SET_COOKIE));
    }

    #[tokio::test]
    async fn group_csrf_filter_judges_api_by_full_path() {
        let app = router();
        let req = Request::post("/api/v1/x").body(Body::empty()).unwrap();
        assert_eq!(send(&app, req).await.0.status(), StatusCode::OK);

        // 접두사를 뺀 경로가 /api 로 시작해도 API 가 아니므로 검사한다
        let req = Request::post("/admin/api/x").body(Body::empty()).unwrap();
        assert_eq!(send(&app, req).await.0.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn failed_validation_does_not_store_secrets() {
        let app = router();
        let req = Request::post("/register")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(
                "email=bad&name=gil&password=pw1&password_confirm=pw1&newPassword=pw1\
                 &_csrf_token=t&api_secret=s",
            ))
            .unwrap();
        let (res, _) = send(&app, req).await;
        let cookie = res.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();

        let req = Request::get("/old")
            .header(header::COOKIE, cookie)
            .body(Body::empty())
            .unwrap();
        let old: HashMap<String, String> = serde_json::from_str(&send(&app, req).await.1).unwrap();
        let mut keys: Vec<_> = old.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["email", "name"]);
    }
}
