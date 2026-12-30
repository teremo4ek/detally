use axum::routing::get;
use detally::cli;
use detally::common::config::Config;
#[cfg(debug_assertions)]
use detally::common::debug_setup;
use detally::common::state::AppState;
use detally::web::routes;
use tracing_subscriber::EnvFilter;

const USAGE: &str = "Usage: detally [cli]

  (no argument)  start the web server
  cli            start the interactive CLI
";

#[tokio::main]
async fn main() {
    match std::env::args().nth(1).as_deref() {
        None => run_server().await,
        Some("cli") => cli::run().await,
        Some("--help" | "-h" | "help") => print!("{USAGE}"),
        Some("--version" | "-V") => println!("detally {}", env!("CARGO_PKG_VERSION")),
        Some(_) => {
            eprintln!("Unknown argument. Usage: detally [cli]");
            std::process::exit(2);
        }
    }
}

async fn run_server() {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();

    let config = Config::from_env();
    #[cfg(debug_assertions)]
    let config = {
        let mut config = config;
        config.jwt_secret = debug_setup::DEBUG_JWT_SECRET.into();
        config
    };
    let state = AppState::from_config(&config)
        .await
        .expect("failed to initialize database");

    #[cfg(debug_assertions)]
    {
        debug_setup::seed_debug_user(&state).await;
        debug_setup::print_debug_banner();
    }

    let app = routes::create_router(state)
        .route("/health", get(|| async { "ok" }));

    let addr = format!("0.0.0.0:{}", config.port);
    tracing::info!("server starting on {} (web: http://localhost:{})", addr, config.port);

    let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
