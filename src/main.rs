mod app;
mod cli;
#[cfg(test)]
mod docs_check;
mod framework;

use framework::{
    config::AppConfig,
    core::{App, AppResult, Ctx, Filter},
    csrf::CsrfFilter,
    observability,
    rate_limit::RateLimitFilter,
};
use minijinja::context;

async fn home(ctx: Ctx) -> AppResult {
    ctx.view("home.html", context! { title => "AILeno" })
}

/// `wasm` feature 예제. `WASM_FILTER_DIR` 을 지정하면 `/api/wasm/me` 를 Wasm 필터 뒤에 둔다.
/// 플러그인은 ai-Nex 의 bearer-auth 예제를 `10_auth.wasm` 이름으로 넣는다.
#[cfg(feature = "wasm")]
fn wasm_example(app: App, config: &AppConfig) -> App {
    use ainex_core::{MemoryStore, Values};
    use framework::wasm_filter::WasmFilter;
    use std::{collections::HashMap, sync::Arc};

    const PLUGIN: &str = "10_auth.wasm";

    async fn me(ctx: Ctx) -> AppResult {
        let user = ctx.header("x-user-id").unwrap_or_default().to_string();
        ctx.api_ok(serde_json::json!({ "user_id": user }), "ok")
    }

    let dir = framework::config::env("WASM_FILTER_DIR", "");
    if dir.is_empty() {
        return app;
    }
    let mut options = WasmFilter::options(dir);
    // 파일이 사라지면 인증 없이 통과하지 않고 이전 플러그인을 유지한다
    options.required = vec![PLUGIN.to_string()];
    let token = framework::config::env("WASM_DEMO_TOKEN", "");
    if !token.is_empty() {
        let values = HashMap::from([(format!("token:{token}"), "demo".to_string())]);
        options.store = Arc::new(MemoryStore::new(Values::from([(
            PLUGIN.to_string(),
            values,
        )])));
    }
    match WasmFilter::new(options, config.trust_proxy, &["x-user-id"]) {
        Ok(filter) => app.group("/api/wasm", &[Arc::new(filter)], |g| g.get("/me", me)),
        Err(e) => {
            tracing::error!(error = %format_args!("{e:#}"), "Wasm 필터 초기화 실패");
            std::process::exit(1);
        }
    }
}

/// 문서 사이트. 배포 빌드가 `public/docs/`에 만든 mdBook 결과물로 보낸다.
async fn docs(ctx: Ctx) -> AppResult {
    ctx.redirect("/public/docs/index.html")
}

/// 라우트·전역 필터·Job 등록. 서버와 `cargo spark routes`가 함께 사용하므로
/// 크론 가동처럼 부수효과가 있는 코드는 여기에 두지 않는다(`main`에 둔다).
#[cfg_attr(not(feature = "wasm"), allow(unused_variables))]
fn routes(app: App, config: &AppConfig) -> App {
    // 가장 먼저 실행: 폭주 요청을 세션/CSRF 처리 전에 저비용으로 차단
    let rate_limit = RateLimitFilter::from_config(app.cache_handle(), "global");
    let app = app
        .global_filter(rate_limit)
        .global_filter(CsrfFilter::boxed())
        .get("/", home)
        .get("/docs", docs)
        // 끝 슬래시 주소(/docs/)도 같은 곳으로 보낸다(없으면 404)
        .get("/docs/", docs)
        // ci4-board 핵심 읽기 API (이슈 #62)
        .group("/api/v1", &[], |g| {
            use app::controllers::board_api as b;
            g.get("/boards", b::boards)
                .get("/boards/:slug", b::board_show)
                .get("/boards/:slug/articles", b::articles)
                .get("/boards/:slug/articles/:id", b::article_show)
                .get("/boards/:slug/articles/:id/comments", b::comments)
        });
    #[cfg(feature = "wasm")]
    let app = wasm_example(app, config);
    app
}

#[tokio::main]
async fn main() {
    cli::handle_cli(routes, || async {
        let config = AppConfig::init();
        observability::init_logging(config);
        let app = match App::from_config(config).await {
            Ok(app) => app,
            Err(e) => {
                tracing::error!(error = %e, "애플리케이션 초기화 실패 (DB 연결/마이그레이션 확인)");
                std::process::exit(1);
            }
        };

        // 메모리 캐시는 상한(10,000개) 초과 시 항목이 퇴출돼 로그인 잠금이 풀릴 수 있고 인스턴스 간 공유도 안 된다
        if config.cache_driver == framework::config::CacheDriver::Memory {
            tracing::warn!(
                "CACHE_DRIVER=memory: rate limit·로그인 잠금이 프로세스 단위이며 대량 요청 시 퇴출될 수 있습니다. 운영에서는 redis를 권장합니다."
            );
        }
        routes(app, config).run(&config.bind_addr()).await;
    })
    .await;
}
