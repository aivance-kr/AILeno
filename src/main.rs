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

#[tokio::main]
async fn main() {
    cli::handle_cli(|| async {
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
        // 가장 먼저 실행: 폭주 요청을 세션/CSRF 처리 전에 저비용으로 차단
        let rate_limit = RateLimitFilter::from_config(app.cache_handle(), "global");
        app.global_filter(rate_limit)
            .global_filter(CsrfFilter::boxed())
            .get("/", home)
            .run(&config.bind_addr())
            .await;
    })
    .await;
}
