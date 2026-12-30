mod commands;
mod line_io;
mod session;
mod style;
mod views;

use std::io::{self, IsTerminal};
use uuid::Uuid;

use crate::common::config::Config;
#[cfg(debug_assertions)]
use crate::common::debug_setup;
use crate::common::error::AppError;
use crate::common::state::AppState;

pub async fn run() {
    dotenvy::dotenv().ok();
    let Some(database_url) = std::env::var("DATABASE_URL")
        .ok()
        .filter(|url| !url.trim().is_empty())
    else {
        eprintln!(
            "Error: DATABASE_URL is not set. Copy .env.sample to .env and point DATABASE_URL to a database outside the repository."
        );
        std::process::exit(1);
    };
    let config = Config {
        // token is discarded within the session; the secret never leaves the process
        jwt_secret: Uuid::new_v4().to_string(),
        jwt_expires_in: 3600,
        port: 0,
        database_url,
    };
    let state = match AppState::from_config(&config).await {
        Ok(state) => state,
        Err(e) => fail(e),
    };
    #[cfg(debug_assertions)]
    debug_setup::seed_debug_user(&state).await;
    style::enable_if_supported();
    let result = if should_use_editor(io::stdin().is_terminal(), io::stdout().is_terminal())
        && let Ok(mut editor_io) = line_io::EditorLineIo::new()
    {
        session::run(&mut editor_io, state).await
    } else {
        let mut input = io::stdin().lock();
        let mut output = io::stdout();
        let mut plain_io = line_io::PlainLineIo::new(&mut input, &mut output);
        session::run(&mut plain_io, state).await
    };
    if let Err(e) = result {
        fail(e);
    }
}

fn fail(e: AppError) -> ! {
    eprintln!("{} {}", style::red("Error:"), views::error_text(&e));
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_should_use_editor_requires_both_ttys() {
        assert!(should_use_editor(true, true));
        assert!(!should_use_editor(true, false));
        assert!(!should_use_editor(false, true));
        assert!(!should_use_editor(false, false));
    }
}

fn should_use_editor(stdin_tty: bool, stdout_tty: bool) -> bool {
    stdin_tty && stdout_tty
}
