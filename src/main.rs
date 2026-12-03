mod app;
mod cli;
mod framework;

use framework::{
    config::AppConfig,
    core::{App, AppResult, Ctx, Filter},
    csrf::CsrfFilter,
    observability,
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

        app.global_filter(CsrfFilter::boxed())
            .get("/", home)
            .run(&config.bind_addr())
            .await;
    })
    .await;
}
