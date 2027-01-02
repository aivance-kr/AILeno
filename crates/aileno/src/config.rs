use std::env;
use std::sync::OnceLock;

/// 전역 싱글톤 설정 저장소 (어디서든 `AppConfig::get()`으로 접근)
static CONFIG: OnceLock<AppConfig> = OnceLock::new();

/// CI4 스타일 `env("KEY", "기본값")` 헬퍼
pub fn env(key: &str, default: &str) -> String {
    env::var(key).unwrap_or_else(|_| default.to_string())
}

/// 불리언 환경변수 (true/1/yes/on → true)
pub fn env_bool(key: &str, default: bool) -> bool {
    match env::var(key) {
        Ok(val) => matches!(val.to_lowercase().as_str(), "true" | "1" | "yes" | "on"),
        Err(_) => default,
    }
}

/// 숫자 환경변수
pub fn env_num<T: std::str::FromStr>(key: &str, default: T) -> T {
    env::var(key)
        .ok()
        .and_then(|v| v.parse::<T>().ok())
        .unwrap_or(default)
}

/// 초 단위 설정값 → 시간. 0은 끔(`None`)
pub(crate) fn secs_or_off(secs: u64) -> Option<std::time::Duration> {
    (secs > 0).then(|| std::time::Duration::from_secs(secs))
}

/// 개발 환경 여부. 알려진 개발용 값만 true — 그 외(오타 포함)는 운영과 같은 안전 쪽 기본값을 쓴다.
fn is_dev_env(app_env: &str) -> bool {
    matches!(
        app_env.trim().to_lowercase().as_str(),
        "development" | "dev" | "local" | "test"
    )
}

/// 개발 환경이 아닐 때 JWT_SECRET 최소 길이(HS256 키로 충분한 엔트로피)
const MIN_JWT_SECRET_LEN: usize = 32;
/// 저장소에 공개된 키들. `APP_ENV`를 개발용 값으로 명시했을 때만 허용한다.
const DEV_JWT_SECRET: &str = "dev-only-insecure-jwt-secret-change-me";
const EXAMPLE_JWT_SECRET: &str = "change-me-in-production";

/// JWT 서명 키를 정한다. 공개된 키로 서버가 뜨면 누구나 토큰을 위조할 수 있으므로,
/// 개발 환경이라고 명시한 경우가 아니면 누락·공개된 키·짧은 키를 거부한다.
/// `APP_ENV`와 `JWT_SECRET`이 둘 다 없으면 프로세스마다 임의 키를 만든다(재시작 시 토큰 무효).
fn resolve_jwt_secret(app_env: Option<&str>, secret: Option<&str>) -> Result<String, String> {
    if app_env.is_some_and(is_dev_env) {
        return Ok(secret.unwrap_or(DEV_JWT_SECRET).to_string());
    }
    let hint = "(예: openssl rand -base64 48, 로컬 개발이면 APP_ENV=development)";
    let env_name = app_env.unwrap_or("미설정");
    match secret {
        None if app_env.is_none() => Ok(format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        )),
        None | Some("" | DEV_JWT_SECRET | EXAMPLE_JWT_SECRET) => Err(format!(
            "APP_ENV={env_name} 에서는 JWT_SECRET을 공개되지 않은 값으로 반드시 설정해야 합니다. {hint}"
        )),
        Some(s) if s.len() < MIN_JWT_SECRET_LEN => Err(format!(
            "APP_ENV={env_name} 의 JWT_SECRET은 {MIN_JWT_SECRET_LEN}바이트 이상이어야 합니다. {hint}"
        )),
        Some(s) => Ok(s.to_string()),
    }
}

/// 세션 저장소 종류 (`SESSION_DRIVER=memory|database|redis|file` (`mysql` 은 `database` 의 옛 이름)).
/// `redis` 는 `redis` feature 가 필요하다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SessionDriver {
    Memory,
    Mysql,
    Redis,
    File,
}

impl SessionDriver {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "memory" => Some(Self::Memory),
            // `mysql` 은 옛 이름이다. MariaDB·PostgreSQL 에서도 DB 세션을 뜻한다.
            "database" | "mysql" => Some(Self::Mysql),
            "redis" => Some(Self::Redis),
            "file" => Some(Self::File),
            _ => None,
        }
    }
}

/// `redis` feature 없이 빌드했는데 드라이버가 redis 일 때의 안내.
/// 조용히 다른 저장소로 바꾸면 인스턴스 간 공유가 깨지므로 부팅을 거부한다.
#[cfg(not(feature = "redis"))]
pub(crate) const REDIS_FEATURE_OFF: &str = "이 빌드에는 Redis 지원이 없습니다. \
    Cargo.toml 의 aileno 의존성에 features = [\"redis\"] 를 추가해 다시 빌드하세요.";

/// 캐시 저장소 종류 (`CACHE_DRIVER=memory|redis`). `redis` 는 `redis` feature 가 필요하다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CacheDriver {
    Memory,
    Redis,
}

impl CacheDriver {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "memory" => Some(Self::Memory),
            "redis" => Some(Self::Redis),
            _ => None,
        }
    }
}

/// 프레임워크 설정 전체.
///
/// 필드가 늘어도 앱 코드가 깨지지 않도록 `#[non_exhaustive]` 다. 다른 crate 에서는 리터럴로 만들 수 없고,
/// [`AppConfig::from_env`] 로 받은 값의 필드를 바꿔 쓴다.
///
/// ```no_run
/// let mut config = aileno::config::AppConfig::from_env();
/// config.db_max_connections = 1;
/// ```
///
/// ```compile_fail,E0639
/// let base = aileno::config::AppConfig::from_env();
/// let config = aileno::config::AppConfig { db_max_connections: 1, ..base };
/// ```
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct AppConfig {
    pub app_env: String,
    pub app_name: String,
    pub app_locale: String,
    pub app_host: String,
    pub app_port: u16,
    pub view_dir: String,
    pub database_url: String,
    pub db_max_connections: u32,
    /// 놀고 있어도 유지할 최소 연결 수 (`DB_MIN_CONNECTIONS`)
    pub db_min_connections: u32,
    /// 빈 연결을 기다리는 최대 시간 (`DB_ACQUIRE_TIMEOUT_SECS`). 넘으면 503으로 응답한다
    pub db_acquire_timeout_secs: u64,
    /// 쓰지 않는 연결을 닫기까지의 시간 (`DB_IDLE_TIMEOUT_SECS`, 0이면 닫지 않음)
    pub db_idle_timeout_secs: u64,
    /// 연결을 새로 바꾸기까지의 시간 (`DB_MAX_LIFETIME_SECS`, 0이면 바꾸지 않음)
    pub db_max_lifetime_secs: u64,
    pub auto_migrate: bool,
    pub session_driver: SessionDriver,
    /// 파일 세션 디렉터리 (`SESSION_FILE_PATH`, `SESSION_DRIVER=file`일 때)
    pub session_file_path: String,
    pub session_lifetime_hours: i64,
    pub session_secure: bool,
    /// 세션 쿠키 SameSite (`SESSION_SAME_SITE`: strict | lax). 기본 strict
    pub session_same_site_lax: bool,
    /// 보안 응답 헤더 (`SECURITY_HEADERS`, 기본 on)
    pub security_headers: bool,
    pub security_frame_options: String,
    /// 0이면 HSTS 미전송. 기본: production이고 SESSION_SECURE=true일 때 1년
    pub security_hsts_max_age_secs: u64,
    /// 비어 있으면 CSP 미전송
    pub security_csp: String,
    pub security_csp_report_only: bool,
    pub cache_driver: CacheDriver,
    pub redis_url: String,
    pub cache_prefix: String,
    pub rate_limit_enabled: bool,
    pub rate_limit_max: u32,
    pub rate_limit_window_secs: u64,
    pub rate_limit_fail_open: bool,
    pub login_max_attempts: u32,
    pub login_attempt_window_secs: u64,
    pub trust_proxy: bool,
    /// 허용 출처 목록 (`CORS_ORIGINS`, 쉼표 구분). 비어 있으면 CORS 비활성
    pub cors_origins: Vec<String>,
    pub cors_credentials: bool,
    pub cors_max_age_secs: u64,
    pub max_body_mb: usize,
    /// 요청 헤더를 기다리는 최대 시간(초) (`HEADER_TIMEOUT_SECS`, 0이면 제한 없음). 요청 사이에 쉬는 연결도 같이 닫는다
    pub header_timeout_secs: u64,
    /// 요청 본문 전송이 멈추거나 지나치게 느릴 때 끊기까지의 시간(초) (`BODY_TIMEOUT_SECS`, 0이면 제한 없음)
    pub body_timeout_secs: u64,
    /// 컨트롤러 액션의 최대 실행 시간(초) (`REQUEST_TIMEOUT_SECS`, 기본 0 = 제한 없음)
    pub request_timeout_secs: u64,
    /// 종료 신호 뒤 처리 중인 요청을 기다리는 최대 시간(초) (`SHUTDOWN_TIMEOUT_SECS`)
    pub shutdown_timeout_secs: u64,
    pub jwt_secret: String,
    /// 폐기 목록 조회 실패 시 JWT 인증을 통과시킬지 (`JWT_REVOCATION_FAIL_OPEN`, 기본: 개발 환경만 true)
    pub jwt_revocation_fail_open: bool,
    /// http 요청을 https로 되돌릴지 (`FORCE_HTTPS`). 프록시 뒤(`TRUST_PROXY=true`)에서만 쓸 수 있다
    pub force_https: bool,
    /// 리다이렉트를 허용하는 호스트 목록 (`FORCE_HTTPS_HOSTS`). `FORCE_HTTPS=true`면 필수
    pub force_https_hosts: Vec<String>,
    pub jwt_expire_hours: i64,
}

impl AppConfig {
    /// `.env`를 로드하고 설정을 1회 초기화한다. `.env`가 없어도 OS 환경변수만으로 동작한다.
    pub fn init() -> &'static Self {
        CONFIG.get_or_init(Self::from_env)
    }

    /// `.env`와 환경변수를 읽어 새 설정 값을 만든다. 잘못된 값이면 `init()`처럼 안내 후 종료한다.
    ///
    /// 전역 설정은 바꾸지 않는다. JWT·로그인 제한·업로드 크기처럼 `AppConfig::get()`을 읽는 기능에는
    /// 여기서 바꾼 값이 적용되지 않고, 이 값을 인자로 넘긴 함수(`App::with_pool` 등)에만 적용된다.
    pub fn from_env() -> Self {
        let _ = dotenvy::dotenv();
        let app_env = env("APP_ENV", "development");
        let is_prod = app_env.eq_ignore_ascii_case("production");
        let is_dev = is_dev_env(&app_env);

        let jwt_secret = match resolve_jwt_secret(
            env::var("APP_ENV").ok().as_deref(),
            env::var("JWT_SECRET").ok().as_deref(),
        ) {
            Ok(secret) => secret,
            Err(msg) => {
                eprintln!("❌ 치명적 오류: {msg}");
                std::process::exit(1);
            }
        };
        let trust_proxy = env_bool("TRUST_PROXY", false);
        let force_https = env_bool("FORCE_HTTPS", false);
        let force_https_hosts = crate::force_https::parse_hosts(&env("FORCE_HTTPS_HOSTS", ""));
        if force_https {
            if let Err(msg) = crate::force_https::validate_hosts(&force_https_hosts) {
                eprintln!("❌ {msg}");
                std::process::exit(1);
            }
        }
        if force_https && !trust_proxy {
            eprintln!(
                    "❌ FORCE_HTTPS=true 는 TRUST_PROXY=true(TLS를 끝내는 프록시가 X-Forwarded-Proto를 붙이는 구성)에서만 쓸 수 있습니다."
                );
            std::process::exit(1);
        }

        // 기본값은 database(영속). 개발 중 DB 없이 쓰려면 SESSION_DRIVER=memory
        let driver_raw = env("SESSION_DRIVER", "database");
        let Some(session_driver) = SessionDriver::parse(&driver_raw) else {
            eprintln!(
                    "❌ SESSION_DRIVER='{driver_raw}' 는 지원하지 않습니다. (memory | database | redis | file; mysql 도 database 로 받음)"
                );
            std::process::exit(1);
        };

        // 기본값 memory: 설정이 없어도 부팅이 실패하지 않는다
        let cache_raw = env("CACHE_DRIVER", "memory");
        let Some(cache_driver) = CacheDriver::parse(&cache_raw) else {
            eprintln!("❌ CACHE_DRIVER='{cache_raw}' 는 지원하지 않습니다. (memory | redis)");
            std::process::exit(1);
        };
        let redis_url = env("REDIS_URL", "redis://127.0.0.1:6379");

        let cors_origins = crate::cors::parse_origins(&env("CORS_ORIGINS", ""));
        let cors_credentials = env_bool("CORS_CREDENTIALS", false);
        let cors_max_age_secs = env_num("CORS_MAX_AGE_SECS", 600);
        if let Err(msg) =
            crate::cors::build_cors_layer(&cors_origins, cors_credentials, cors_max_age_secs)
        {
            eprintln!("❌ {msg}");
            std::process::exit(1);
        }

        let session_secure = env_bool("SESSION_SECURE", !is_dev);
        let same_site_raw = env("SESSION_SAME_SITE", "strict");
        let session_same_site_lax = match same_site_raw.trim().to_ascii_lowercase().as_str() {
            "strict" => false,
            "lax" => true,
            _ => {
                eprintln!(
                    "❌ SESSION_SAME_SITE='{same_site_raw}' 는 지원하지 않습니다. (strict | lax)"
                );
                std::process::exit(1);
            }
        };
        let security_headers = env_bool("SECURITY_HEADERS", true);
        let security_frame_options = env("SECURITY_FRAME_OPTIONS", "DENY");
        let security_hsts_max_age_secs = env_num(
            "SECURITY_HSTS_MAX_AGE_SECS",
            if !is_dev && session_secure {
                31_536_000
            } else {
                0
            },
        );
        let security_csp = env("SECURITY_CSP", "");
        let security_csp_report_only = env_bool("SECURITY_CSP_REPORT_ONLY", true);
        if let Err(msg) = crate::security_headers::SecurityHeaders::build(
            &crate::security_headers::SecurityHeadersSettings {
                enabled: security_headers,
                frame_options: security_frame_options.clone(),
                hsts_max_age_secs: security_hsts_max_age_secs,
                csp: security_csp.clone(),
                csp_report_only: security_csp_report_only,
            },
        ) {
            eprintln!("❌ {msg}");
            std::process::exit(1);
        }

        Self {
            app_name: env("APP_NAME", "AILeno App"),
            app_locale: env("APP_LOCALE", "ko"),
            app_host: env("APP_HOST", "127.0.0.1"),
            app_port: env_num("APP_PORT", 3000),
            view_dir: env("VIEW_DIR", "views"),
            database_url: env("DATABASE_URL", ""),
            db_max_connections: env_num("DB_MAX_CONNECTIONS", 10),
            db_min_connections: env_num("DB_MIN_CONNECTIONS", 0),
            db_acquire_timeout_secs: env_num("DB_ACQUIRE_TIMEOUT_SECS", 30),
            db_idle_timeout_secs: env_num("DB_IDLE_TIMEOUT_SECS", 600),
            db_max_lifetime_secs: env_num("DB_MAX_LIFETIME_SECS", 1800),
            auto_migrate: env_bool("AUTO_MIGRATE", is_prod),
            session_driver,
            session_file_path: env("SESSION_FILE_PATH", "storage/sessions"),
            session_lifetime_hours: env_num("SESSION_LIFETIME_HOURS", 2),
            session_secure,
            session_same_site_lax,
            security_headers,
            security_frame_options,
            security_hsts_max_age_secs,
            security_csp,
            security_csp_report_only,
            cache_driver,
            redis_url,
            cache_prefix: env("CACHE_PREFIX", "aileno:"),
            rate_limit_enabled: env_bool("RATE_LIMIT_ENABLED", true),
            rate_limit_max: env_num("RATE_LIMIT_MAX", 120),
            rate_limit_window_secs: env_num("RATE_LIMIT_WINDOW_SECS", 60),
            rate_limit_fail_open: env_bool("RATE_LIMIT_FAIL_OPEN", is_dev),
            login_max_attempts: env_num("LOGIN_MAX_ATTEMPTS", 5),
            login_attempt_window_secs: env_num("LOGIN_ATTEMPT_WINDOW_SECS", 900),
            trust_proxy,
            force_https,
            force_https_hosts,
            cors_origins,
            cors_credentials,
            cors_max_age_secs,
            max_body_mb: env_num("MAX_BODY_MB", 20),
            header_timeout_secs: env_num("HEADER_TIMEOUT_SECS", 75),
            body_timeout_secs: env_num("BODY_TIMEOUT_SECS", 30),
            request_timeout_secs: env_num("REQUEST_TIMEOUT_SECS", 0),
            shutdown_timeout_secs: env_num("SHUTDOWN_TIMEOUT_SECS", 10),
            jwt_secret,
            jwt_revocation_fail_open: env_bool("JWT_REVOCATION_FAIL_OPEN", is_dev),
            jwt_expire_hours: env_num("JWT_EXPIRE_HOURS", 24),
            app_env,
        }
    }

    pub fn get() -> &'static Self {
        Self::init()
    }

    pub fn is_dev(&self) -> bool {
        self.app_env.eq_ignore_ascii_case("development")
    }

    pub fn bind_addr(&self) -> String {
        format!("{}:{}", self.app_host, self.app_port)
    }

    /// DB가 필요한 명령에서만 호출한다. 미설정이면 안내 후 종료.
    pub fn require_database_url(&self) -> &str {
        if self.database_url.is_empty() {
            eprintln!("❌ .env 또는 환경변수에 'DATABASE_URL'이 설정되지 않았습니다.");
            eprintln!(
                "   예: DATABASE_URL={}://root:password@127.0.0.1/aileno",
                crate::dialect::URL_SCHEMES[0]
            );
            std::process::exit(1);
        }
        &self.database_url
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_dev_envs_are_dev() {
        for e in ["development", "Dev", " local ", "test"] {
            assert!(is_dev_env(e), "{e}");
        }
        for e in ["production", "prod", "staging", "", "develop"] {
            assert!(!is_dev_env(e), "{e}");
        }
    }

    #[test]
    fn session_driver_parses_known_values() {
        assert_eq!(SessionDriver::parse("memory"), Some(SessionDriver::Memory));
        assert_eq!(SessionDriver::parse(" MySQL "), Some(SessionDriver::Mysql));
        assert_eq!(SessionDriver::parse("Redis"), Some(SessionDriver::Redis));
        assert_eq!(SessionDriver::parse("file"), Some(SessionDriver::File));
        assert_eq!(SessionDriver::parse("postgres"), None);
    }

    #[test]
    fn cache_driver_parses_known_values() {
        assert_eq!(CacheDriver::parse("memory"), Some(CacheDriver::Memory));
        assert_eq!(CacheDriver::parse(" Redis "), Some(CacheDriver::Redis));
        assert_eq!(CacheDriver::parse("file"), None);
    }

    const STRONG: &str = "0123456789abcdef0123456789abcdef-strong";

    #[test]
    fn non_dev_env_rejects_missing_public_or_short_jwt_secret() {
        for e in ["production", "prod", "staging", "develop", ""] {
            for secret in [
                None,
                Some(""),
                Some(DEV_JWT_SECRET),
                Some(EXAMPLE_JWT_SECRET),
                Some("short"),
            ] {
                assert!(
                    resolve_jwt_secret(Some(e), secret).is_err(),
                    "APP_ENV={e:?} secret={secret:?}"
                );
            }
            assert_eq!(
                resolve_jwt_secret(Some(e), Some(STRONG)).as_deref(),
                Ok(STRONG)
            );
        }
    }

    #[test]
    fn explicit_dev_env_keeps_convenient_jwt_secret() {
        assert_eq!(
            resolve_jwt_secret(Some("development"), None).as_deref(),
            Ok(DEV_JWT_SECRET)
        );
        assert_eq!(
            resolve_jwt_secret(Some("test"), Some("short")).as_deref(),
            Ok("short")
        );
    }

    #[test]
    fn unset_app_env_never_uses_public_jwt_secret() {
        let a = resolve_jwt_secret(None, None).unwrap();
        let b = resolve_jwt_secret(None, None).unwrap();
        assert!(a.len() >= MIN_JWT_SECRET_LEN);
        assert_ne!(a, b, "프로세스마다 다른 임의 키");
        for public in [DEV_JWT_SECRET, EXAMPLE_JWT_SECRET] {
            assert!(resolve_jwt_secret(None, Some(public)).is_err());
        }
        assert_eq!(
            resolve_jwt_secret(None, Some(STRONG)).as_deref(),
            Ok(STRONG)
        );
    }

    #[test]
    fn example_jwt_secret_matches_env_example() {
        let example = include_str!("../../../apps/aileno/.env.example");
        assert!(example.contains(&format!("JWT_SECRET={EXAMPLE_JWT_SECRET}")));
    }
}
