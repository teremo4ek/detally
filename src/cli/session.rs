use validator::Validate;

#[cfg(debug_assertions)]
use crate::common::debug_setup;
use crate::common::error::{AppError, AppResult};
use crate::common::models::{LoginRequest, RegisterRequest, User};
use crate::common::services::auth_service;
use crate::common::state::AppState;

use super::commands::{self, Outcome};
use super::line_io::LineIo;
use super::style;
use super::views;

pub(crate) async fn run(io: &mut dyn LineIo, state: AppState) -> AppResult<()> {
    write_line(io, "Detally CLI")?;

    let user = match authenticate(io, &state).await? {
        Some(user) => user,
        None => {
            write_line(io, "Bye!")?;
            return Ok(());
        }
    };
    write_line(io, "Type 'help' for available commands.")?;

    while let Some(line) = io.read_line("detally> ")? {
        if line.is_empty() {
            continue;
        }
        io.add_history(&line);

        let command = match commands::parse_command(&line, chrono::Local::now().date_naive()) {
            Ok(command) => command,
            Err(e) => {
                write_error(io, &e)?;
                continue;
            }
        };

        let result =
            commands::execute(&state, user.id, &command, &mut |text| write_line(io, text)).await;
        match result {
            Ok(Outcome::Output(text)) => write_line(io, &text)?,
            Ok(Outcome::Exit) => break,
            Err(e) => write_error(io, &e)?,
        }
    }

    write_line(io, "Bye!")?;
    Ok(())
}

enum AuthFlow {
    Authenticated(User),
    Retry,
    Exit,
}

async fn authenticate(io: &mut dyn LineIo, state: &AppState) -> AppResult<Option<User>> {
    loop {
        write_line(io, "1) Login")?;
        write_line(io, "2) Register")?;
        #[cfg(debug_assertions)]
        write_line(
            io,
            &format!("3) Continue as debug user ({})", debug_setup::DEBUG_EMAIL),
        )?;
        let Some(choice) = io.read_auth_line("Choose: ")? else {
            return Ok(None);
        };
        match choice.as_str() {
            "1" => match login_flow(io, state).await? {
                AuthFlow::Authenticated(user) => return Ok(Some(user)),
                AuthFlow::Exit => return Ok(None),
                AuthFlow::Retry => {}
            },
            "2" => match register_flow(io, state).await? {
                AuthFlow::Authenticated(user) => return Ok(Some(user)),
                AuthFlow::Exit => return Ok(None),
                AuthFlow::Retry => {}
            },
            #[cfg(debug_assertions)]
            "3" => {
                debug_setup::seed_debug_user(state).await;
                let Some(user) =
                    auth_service::find_by_id(state, debug_setup::DEBUG_USER_ID).await?
                else {
                    return Err(AppError::Internal(
                        "debug user missing after seeding".into(),
                    ));
                };
                write_line(io, &format!("Logged in as {}", user.email))?;
                return Ok(Some(user));
            }
            other => {
                #[cfg(debug_assertions)]
                let options = "1, 2 or 3";
                #[cfg(not(debug_assertions))]
                let options = "1 or 2";
                write_line(
                    io,
                    &format!(
                        "{} unknown option '{other}', enter {options}",
                        style::red("Error:")
                    ),
                )?;
            }
        }
    }
}

async fn login_flow(io: &mut dyn LineIo, state: &AppState) -> AppResult<AuthFlow> {
    let Some(email) = io.read_auth_line("Email: ")? else {
        return Ok(AuthFlow::Exit);
    };
    let Some(password) = io.read_password("Password: ")? else {
        return Ok(AuthFlow::Exit);
    };

    let req = LoginRequest { email, password };
    if let Err(e) = req.validate() {
        write_error(io, &AppError::from(e))?;
        return Ok(AuthFlow::Retry);
    }

    match auth_service::login(
        state,
        &req.email,
        &req.password,
        &state.jwt_secret,
        state.jwt_expires_in,
    )
    .await
    {
        Ok((_token, user)) => {
            write_line(io, &format!("Logged in as {}", user.email))?;
            Ok(AuthFlow::Authenticated(user))
        }
        Err(e) => {
            write_error(io, &e)?;
            Ok(AuthFlow::Retry)
        }
    }
}

async fn register_flow(io: &mut dyn LineIo, state: &AppState) -> AppResult<AuthFlow> {
    let Some(email) = io.read_auth_line("Email: ")? else {
        return Ok(AuthFlow::Exit);
    };
    let Some(password) = io.read_password("Password: ")? else {
        return Ok(AuthFlow::Exit);
    };

    let req = RegisterRequest { email, password };
    if let Err(e) = req.validate() {
        write_error(io, &AppError::from(e))?;
        return Ok(AuthFlow::Retry);
    }

    match auth_service::register(
        state,
        req.email,
        req.password,
        &state.jwt_secret,
        state.jwt_expires_in,
    )
    .await
    {
        Ok((_token, user)) => {
            write_line(
                io,
                &format!("Registered and logged in as {}", user.email),
            )?;
            Ok(AuthFlow::Authenticated(user))
        }
        Err(e) => {
            write_error(io, &e)?;
            Ok(AuthFlow::Retry)
        }
    }
}

fn write_line(io: &mut dyn LineIo, text: &str) -> AppResult<()> {
    io.write_line(text)
}

fn write_error(io: &mut dyn LineIo, e: &AppError) -> AppResult<()> {
    io.write_line(&format!(
        "{} {}",
        style::red("Error:"),
        views::error_text(e)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::config::Config;
    use crate::common::services::usd_conversion;
    use rust_decimal::dec;

    async fn run_script(script: &str) -> String {
        let state = AppState::from_config(&Config {
            jwt_secret: "test_secret".into(),
            jwt_expires_in: 3600,
            port: 0,
            database_url: "sqlite::memory:".into(),
        })
        .await
        .unwrap();
        usd_conversion::seed_usd_rates(&state, dec!(2.8230)).await;
        let mut input = script.as_bytes();
        let mut output = Vec::new();
        let mut io = crate::cli::line_io::PlainLineIo::new(&mut input, &mut output);
        run(&mut io, state).await.unwrap();
        String::from_utf8(output).unwrap()
    }

    #[tokio::test]
    async fn test_register_stats_exit() {
        let out = run_script("2\nnew@example.com\npassword123\nstats\nexit\n").await;
        assert!(out.contains("Registered and logged in as new@example.com"));
        assert!(out.contains("No expenses found for the selected period."));
        assert!(out.contains("Bye!"));
    }

    #[tokio::test]
    async fn test_register_upload_stats() {
        let out = run_script(
            "2\nnew@example.com\npassword123\nupload tests/fixtures/monefy.csv\nstats\nexit\n",
        )
        .await;
        assert!(out.contains("Imported 41 expenses from tests/fixtures/monefy.csv"));
        assert!(out.contains("Converted 40 expenses to USD"));
        assert!(out.contains("Total income"));
        assert!(out.contains("Bye!"));
    }

    #[tokio::test]
    async fn test_register_upload_folder_prints_each_file_then_the_summary() {
        let dir = std::env::temp_dir().join(format!("detally_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        for fixture in ["check3.html", "check4.html", "monefy.csv"] {
            std::fs::copy(format!("tests/fixtures/{fixture}"), dir.join(fixture)).unwrap();
        }
        std::fs::write(dir.join("notes.txt"), "not a receipt").unwrap();
        let out = run_script(&format!(
            "2\nnew@example.com\npassword123\nupload {}\nexit\n",
            dir.display()
        ))
        .await;
        let _ = std::fs::remove_dir_all(&dir);
        let line = |name: &str, text: &str| format!("{name:<24}  {text}");
        let expected = format!(
            "Importing 4 files from {}\n\
             {}\n\
             {}\n\
             {}\n\
             {}\n\
             \n\
             4 files: 2 receipts imported, 41 expenses imported, 1 file not imported\n\
             Converted 40 expenses to USD\n",
            dir.display(),
            line("check3.html", "receipt 2026-09-15, 13.76 BYN, 6 items, pending"),
            line("check4.html", "receipt 2026-08-28, 17.37 BYN, 3 items, pending"),
            line(
                "notes.txt",
                "not imported: expected at least 8 columns, got 1"
            ),
            line("monefy.csv", "41 expenses imported"),
        );
        assert!(out.contains(&expected), "{out}");
        assert!(out.contains("Bye!"));
    }

    #[tokio::test]
    async fn test_eof_at_auth_subprompt_exits_without_menu_reprint() {
        let out = run_script("1\n").await;
        assert!(out.contains("Email: "));
        assert!(out.contains("Bye!"));
        assert_eq!(out.matches("1) Login").count(), 1);
    }

    #[tokio::test]
    async fn test_eof_at_password_prompt_exits_without_menu_reprint() {
        let out = run_script("1\nnew@example.com\n").await;
        assert!(out.contains("Bye!"));
        assert_eq!(out.matches("1) Login").count(), 1);
    }

    #[tokio::test]
    async fn test_login_failure_then_register() {
        let out =
            run_script("1\nnew@example.com\nwrongpass\n2\nnew@example.com\npassword123\nexit\n")
                .await;
        assert!(out.contains("Error: wrong email or password"));
        assert!(out.contains("Registered and logged in as new@example.com"));
    }

    #[tokio::test]
    async fn test_unknown_command_continues() {
        let out = run_script("2\nnew@example.com\npassword123\nfoobar\nhelp\nexit\n").await;
        assert!(out.contains("unknown command 'foobar'"));
        assert!(out.contains("Commands:"));
        assert!(out.contains("Bye!"));
    }

    #[tokio::test]
    async fn test_eof_exits_cleanly() {
        let out = run_script("2\nnew@example.com\npassword123\n").await;
        assert!(out.contains("Registered and logged in as new@example.com"));
        assert!(out.contains("Bye!"));
    }

    #[cfg(debug_assertions)]
    #[tokio::test]
    async fn test_debug_user_option() {
        let out = run_script("3\nstats\nexit\n").await;
        assert!(out.contains("3) Continue as debug user (debug@example.com)"));
        assert!(out.contains("Logged in as debug@example.com"));
        assert!(out.contains("No expenses found for the selected period."));
        assert!(out.contains("Bye!"));
    }
}
