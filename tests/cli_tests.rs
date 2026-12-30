use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use rust_decimal::{Decimal, dec};

fn temp_db_url() -> (String, PathBuf) {
    let path =
        std::env::temp_dir().join(format!("detally_test_{}.db", uuid::Uuid::new_v4()));
    (format!("sqlite:{}", path.display()), path)
}

fn cleanup_db(path: &Path) {
    let _ = std::fs::remove_file(path);
    for suffix in ["-wal", "-shm", "-journal"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

fn cli_command(args: &[&str], db_url: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_detally"));
    command.args(args).env("DATABASE_URL", db_url);
    command
}

fn run_command(command: Command, script: &str) -> (String, String, Option<i32>) {
    run_command_bytes(command, script.as_bytes())
}

fn run_command_bytes(mut command: Command, script: &[u8]) -> (String, String, Option<i32>) {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(script).unwrap();
    drop(stdin);

    let output = child.wait_with_output().unwrap();
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

fn run_cli_with_db(args: &[&str], script: &str, db_url: &str) -> (String, String, Option<i32>) {
    run_command(cli_command(args, db_url), script)
}

fn run_cli(args: &[&str], script: &str) -> (String, String, Option<i32>) {
    let (db_url, db_path) = temp_db_url();
    let result = run_cli_with_db(args, script, &db_url);
    cleanup_db(&db_path);
    result
}

fn fixture_path() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/monefy.csv")
        .to_str()
        .unwrap()
        .to_string()
}

fn pdf_fixture_path() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/check.pdf")
        .to_str()
        .unwrap()
        .to_string()
}

fn html_fixture_path() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/check3.html")
        .to_str()
        .unwrap()
        .to_string()
}

fn photo_fixture_path() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/check_photo.png")
        .to_str()
        .unwrap()
        .to_string()
}

fn receipt_match_fixture_path() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/receipt_match.csv")
        .to_str()
        .unwrap()
        .to_string()
}

fn fixture(name: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
        .to_str()
        .unwrap()
        .to_string()
}

fn temp_folder() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("detally_test_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn folder_line(name: &str, text: &str) -> String {
    format!("{name:<24}  {text}")
}

fn command_replies(stdout: &str) -> Vec<String> {
    stdout
        .split("detally> ")
        .skip(1)
        .map(|reply| reply.trim_end().to_string())
        .collect()
}

fn timeline_row(period: &str, income: Decimal, expense: Decimal, bar: usize) -> String {
    format!(
        "{period:<25}{income:>10.2} USD{expense:>10.2} USD  {}",
        "█".repeat(bar)
    )
}

async fn seed_rate_for(db_url: &str, date: chrono::NaiveDate) {
    let pool = detally::common::db::connect(db_url).await.unwrap();
    sqlx::query(
        "INSERT OR REPLACE INTO nbrb_rates (date, currency, base_currency, rate)
         VALUES (?, 'USD', 'BYN', '2.8230')",
    )
    .bind(date)
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
}

async fn seed_fixture_rates(db_url: &str) {
    let pool = detally::common::db::connect(db_url).await.unwrap();
    let expenses = detally::common::services::expense_service::parse_csv(
        include_str!("fixtures/monefy.csv"),
        uuid::Uuid::new_v4(),
    )
    .unwrap();
    let dates: BTreeSet<chrono::NaiveDate> = expenses.iter().map(|e| e.date).collect();
    for date in dates {
        sqlx::query(
            "INSERT OR REPLACE INTO nbrb_rates (date, currency, base_currency, rate)
             VALUES (?, 'USD', 'BYN', '2.8230')",
        )
        .bind(date)
        .execute(&pool)
        .await
        .unwrap();
    }
    pool.close().await;
}

#[tokio::test]
async fn cli_happy_path() {
    let (db_url, db_path) = temp_db_url();
    seed_fixture_rates(&db_url).await;
    let script = format!(
        "2\nuser@example.com\npassword123\nupload {}\nstats\nexit\n",
        fixture_path()
    );
    let (stdout, _stderr, code) = run_cli_with_db(&["cli"], &script, &db_url);
    assert_eq!(code, Some(0));
    assert!(stdout.contains("Registered and logged in as user@example.com"));
    assert!(stdout.contains("Imported 41 expenses"));
    assert!(stdout.contains("Converted 40 expenses to USD"));
    assert!(stdout.contains("Total income"));
    assert!(stdout.contains("Bye!"));
    cleanup_db(&db_path);
}

#[test]
fn cli_wrong_password_then_register() {
    let script = "1\nuser@example.com\nwrongpass\n2\nuser@example.com\npassword123\nexit\n";
    let (stdout, _stderr, code) = run_cli(&["cli"], script);
    assert_eq!(code, Some(0));
    assert!(stdout.contains("Error: wrong email or password"));
    assert!(stdout.contains("Registered and logged in as user@example.com"));
}

#[test]
fn cli_upload_missing_file() {
    let script = "2\nuser@example.com\npassword123\nupload /nonexistent/x.csv\nexit\n";
    let (stdout, _stderr, code) = run_cli(&["cli"], script);
    assert_eq!(code, Some(0));
    assert!(stdout.contains("cannot read"));
}

#[tokio::test]
async fn cli_upload_folder_imports_every_file_in_order() {
    let (db_url, db_path) = temp_db_url();
    seed_fixture_rates(&db_url).await;
    let dir = temp_folder();
    for name in ["check3.html", "monefy.csv"] {
        std::fs::copy(fixture(name), dir.join(name)).unwrap();
    }
    std::fs::write(dir.join("notes.txt"), "not a receipt").unwrap();
    std::fs::write(dir.join(".DS_Store"), "x").unwrap();
    std::fs::create_dir(dir.join("old")).unwrap();
    std::fs::copy(fixture("check4.html"), dir.join("old/inner.html")).unwrap();
    let script = format!(
        "2\nuser@example.com\npassword123\nupload {}\nreceipts\nexit\n",
        dir.display()
    );
    let (stdout, _stderr, code) = run_cli_with_db(&["cli"], &script, &db_url);
    let untouched = std::fs::read_dir(&dir).unwrap().count() == 5
        && std::fs::read(dir.join("notes.txt")).unwrap() == b"not a receipt";
    let _ = std::fs::remove_dir_all(&dir);
    cleanup_db(&db_path);
    assert_eq!(code, Some(0));
    assert!(stdout.contains(&format!(
        "Importing 3 files from {} (1 subfolder skipped)\n\
         {}\n\
         {}\n\
         {}\n\
         \n\
         3 files: 1 receipt imported, 41 expenses imported, 1 file not imported\n\
         Converted 40 expenses to USD\n",
        dir.display(),
        folder_line("check3.html", "receipt 2026-09-15, 13.76 BYN, 6 items, pending"),
        folder_line("notes.txt", "not imported: expected at least 8 columns, got 1"),
        folder_line("monefy.csv", "41 expenses imported"),
    )), "{stdout}");
    assert!(stdout.contains("13.76"), "{stdout}");
    assert!(!stdout.contains("2026-08-28"), "{stdout}");
    assert!(untouched, "the folder was changed");
}

#[tokio::test]
async fn cli_upload_folder_csv_attaches_the_receipts_before_it() {
    let (db_url, db_path) = temp_db_url();
    seed_rate_for(
        &db_url,
        chrono::NaiveDate::from_ymd_opt(2026, 9, 15).unwrap(),
    )
    .await;
    let dir = temp_folder();
    std::fs::copy(fixture("check3.html"), dir.join("check3.html")).unwrap();
    std::fs::write(
        dir.join("rows.csv"),
        "date,account,category,amount,currency,converted amount,currency,description\n\
         09/15/2026,Payment card,Food,-13.76,BYN,-13.76,BYN,Sosedi\n",
    )
    .unwrap();
    let script = format!(
        "2\nuser@example.com\npassword123\nupload {}\nreceipts\nexit\n",
        dir.display()
    );
    let (stdout, _stderr, code) = run_cli_with_db(&["cli"], &script, &db_url);
    let _ = std::fs::remove_dir_all(&dir);
    cleanup_db(&db_path);
    assert_eq!(code, Some(0));
    assert!(stdout.contains(&format!(
        "Importing 2 files from {}\n\
         {}\n\
         {}\n\
         \n\
         2 files: 1 receipt imported, 1 expense imported\n\
         Converted 1 expenses to USD\n",
        dir.display(),
        folder_line("check3.html", "receipt 2026-09-15, 13.76 BYN, 6 items, pending"),
        folder_line("rows.csv", "1 expense imported, 1 pending receipt attached"),
    )), "{stdout}");
    assert!(stdout.contains("No pending receipts."), "{stdout}");
}

#[test]
fn cli_upload_folder_missing() {
    let script = "2\nuser@example.com\npassword123\nupload /nonexistent/dir\nexit\n";
    let (stdout, _stderr, code) = run_cli(&["cli"], script);
    assert_eq!(code, Some(0));
    assert!(stdout.contains(
        "Error: cannot read '/nonexistent/dir': No such file or directory (os error 2)"
    ), "{stdout}");
}

#[test]
fn cli_upload_folder_empty() {
    let dir = temp_folder();
    std::fs::create_dir(dir.join("sub")).unwrap();
    let script = format!(
        "2\nuser@example.com\npassword123\nupload {}\nexit\n",
        dir.display()
    );
    let (stdout, _stderr, code) = run_cli(&["cli"], &script);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, Some(0));
    assert!(stdout.contains(&format!(
        "No files to import in '{}' (1 subfolder skipped).",
        dir.display()
    )), "{stdout}");
}

#[test]
#[ignore = "needs the built detally-ocr engine (macOS)"]
fn live_ocr_cli_upload_folder_photo() {
    let dir = temp_folder();
    std::fs::copy(fixture("check_photo.png"), dir.join("check_photo.png")).unwrap();
    std::fs::write(dir.join("notes.txt"), "not a receipt").unwrap();
    let script = format!(
        "2\nuser@example.com\npassword123\nupload {}\nexit\n",
        dir.display()
    );
    let (stdout, _stderr, code) = run_cli(&["cli"], &script);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, Some(0));
    assert!(stdout.contains(&format!(
        "Importing 2 files from {}\n\
         {}\n\
         {}\n\
         \n\
         2 files: 1 receipt imported, 1 file not imported\n",
        dir.display(),
        folder_line("check_photo.png", "receipt 2026-11-02, 11.51 BYN, 4 items, pending"),
        folder_line("notes.txt", "not imported: expected at least 8 columns, got 1"),
    )), "{stdout}");
}

#[test]
fn cli_upload_expands_tilde_for_a_folder_and_a_file() {
    let home = std::env::temp_dir().join(format!("detally_home_{}", uuid::Uuid::new_v4()));
    let folder = home.join("receipts");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::copy(fixture("check3.html"), folder.join("check3.html")).unwrap();
    let (db_url, db_path) = temp_db_url();
    let mut command = cli_command(&["cli"], &db_url);
    command.env("HOME", &home);
    let (stdout, _stderr, code) = run_command(
        command,
        "2\nuser@example.com\npassword123\nupload ~/receipts\nupload ~/receipts/check3.html\nexit\n",
    );
    let _ = std::fs::remove_dir_all(&home);
    cleanup_db(&db_path);
    assert_eq!(code, Some(0));
    assert!(stdout.contains(
        "Importing 1 file from ~/receipts\n\
         check3.html               receipt 2026-09-15, 13.76 BYN, 6 items, pending\n\
         \n\
         1 file: 1 receipt imported\n"
    ), "{stdout}");
    assert!(
        stdout.contains("Receipt already uploaded: 2026-09-15, 13.76 BYN (still pending)"),
        "{stdout}"
    );
}

#[test]
fn cli_unknown_argument_exits_nonzero() {
    let (_stdout, stderr, code) = run_cli(&["bogus"], "");
    assert_eq!(code, Some(2));
    assert!(stderr.contains("Unknown argument"));
}

const USAGE: &str = "Usage: detally [cli]

  (no argument)  start the web server
  cli            start the interactive CLI
";

#[test]
fn cli_help_flags_print_the_usage() {
    for args in [&["--help"][..], &["-h"][..], &["help"][..]] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_detally"));
        command.args(args);
        let (stdout, stderr, code) = run_command(command, "");
        assert_eq!(code, Some(0), "{args:?}");
        assert_eq!(stdout, USAGE, "{args:?}");
        assert!(stderr.is_empty(), "{args:?}: {stderr}");
    }
}

#[test]
fn cli_version_flags_print_the_version() {
    let version = format!("detally {}\n", env!("CARGO_PKG_VERSION"));
    for args in [&["--version"][..], &["-V"][..]] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_detally"));
        command.args(args);
        let (stdout, stderr, code) = run_command(command, "");
        assert_eq!(code, Some(0), "{args:?}");
        assert_eq!(stdout, version, "{args:?}");
        assert!(stderr.is_empty(), "{args:?}: {stderr}");
    }
}

#[test]
fn cli_without_database_url_prints_a_hint() {
    let (stdout, stderr, code) = run_command(cli_command(&["cli"], ""), "");
    assert_eq!(code, Some(1));
    assert!(stdout.is_empty(), "{stdout}");
    assert_eq!(
        stderr,
        "Error: DATABASE_URL is not set. Copy .env.sample to .env and point DATABASE_URL \
         to a database outside the repository.\n"
    );
}

#[test]
fn cli_with_an_unusable_database_exits_with_an_error() {
    let dir = temp_folder();
    let url = format!("sqlite:{}/missing/detally.db", dir.display());
    let (stdout, stderr, code) = run_command(cli_command(&["cli"], &url), "");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, Some(1));
    assert!(stdout.is_empty(), "{stdout}");
    assert!(stderr.starts_with("Error: database error: "), "{stderr}");
}

#[test]
fn cli_exits_with_an_error_when_the_session_fails() {
    let (db_url, db_path) = temp_db_url();
    let (stdout, stderr, code) = run_command_bytes(cli_command(&["cli"], &db_url), b"\xff\n");
    cleanup_db(&db_path);
    assert!(stdout.starts_with("Detally CLI\n"), "{stdout}");
    assert_eq!(code, Some(1));
    assert!(stderr.starts_with("Error: internal error: read failed: "), "{stderr}");
}

#[cfg(debug_assertions)]
#[test]
fn cli_debug_user_option() {
    let (stdout, _stderr, code) = run_cli(&["cli"], "3\nstats\nexit\n");
    assert_eq!(code, Some(0));
    assert!(stdout.contains("Logged in as debug@example.com"));
    assert!(stdout.contains("No expenses for all dates."));
}

#[tokio::test]
async fn cli_data_persists_across_runs() {
    let (db_url, db_path) = temp_db_url();
    seed_fixture_rates(&db_url).await;

    let script = format!(
        "2\nuser@example.com\npassword123\nupload {}\nexit\n",
        fixture_path()
    );
    let (stdout, _stderr, code) = run_cli_with_db(&["cli"], &script, &db_url);
    assert_eq!(code, Some(0));
    assert!(stdout.contains("Imported 41 expenses"));
    assert!(stdout.contains("Converted 40 expenses to USD"));

    let (stdout, _stderr, code) = run_cli_with_db(
        &["cli"],
        "1\nuser@example.com\npassword123\nstats\nexit\n",
        &db_url,
    );
    assert_eq!(code, Some(0));
    assert!(stdout.contains("Logged in as user@example.com"));
    assert!(stdout.contains("Total income"));
    assert!(!stdout.contains("No expenses found"));

    cleanup_db(&db_path);
}

#[tokio::test]
async fn cli_upload_pdf_receipt() {
    let (db_url, db_path) = temp_db_url();
    let script = format!(
        "2\nuser@example.com\npassword123\nupload {}\nstats\nexit\n",
        pdf_fixture_path()
    );
    let (stdout, _stderr, code) = run_cli_with_db(&["cli"], &script, &db_url);
    assert_eq!(code, Some(0));
    assert!(stdout.contains(
        "No matching expense for receipt 2026-11-02, 11.51 BYN — saved as pending, will attach when the CSV row is imported"
    ));
    assert!(!stdout.contains("Groceries"));
    cleanup_db(&db_path);
}

#[tokio::test]
async fn cli_upload_html_receipt_pending() {
    let (db_url, db_path) = temp_db_url();
    let script = format!(
        "2\nuser@example.com\npassword123\nupload {}\nreceipts\nexit\n",
        html_fixture_path()
    );
    let (stdout, _stderr, code) = run_cli_with_db(&["cli"], &script, &db_url);
    assert_eq!(code, Some(0));
    assert!(stdout.contains(
        "No matching expense for receipt 2026-09-15, 13.76 BYN — saved as pending, will attach when the CSV row is imported"
    ));
    assert!(stdout.contains("2026-09-15"));
    assert!(stdout.contains("13.76"));
    cleanup_db(&db_path);
}

#[test]
#[ignore = "needs the built detally-ocr engine (macOS)"]
fn live_ocr_cli_upload_photo_receipt() {
    let script = format!(
        "2\nuser@example.com\npassword123\nupload {}\nexit\n",
        photo_fixture_path()
    );
    let (stdout, _stderr, code) = run_cli(&["cli"], &script);
    assert_eq!(code, Some(0));
    assert!(stdout.contains(
        "No matching expense for receipt 2026-11-02, 11.51 BYN — saved as pending, will attach when the CSV row is imported"
    ));
}

#[tokio::test]
async fn cli_receipt_pending_then_csv_attach() {
    let (db_url, db_path) = temp_db_url();
    seed_rate_for(
        &db_url,
        chrono::NaiveDate::from_ymd_opt(2026, 11, 2).unwrap(),
    )
    .await;

    let script = format!(
        "2\nuser@example.com\npassword123\nupload {}\nreceipts\nexit\n",
        pdf_fixture_path()
    );
    let (stdout, _stderr, code) = run_cli_with_db(&["cli"], &script, &db_url);
    assert_eq!(code, Some(0));
    assert!(stdout.contains(
        "No matching expense for receipt 2026-11-02, 11.51 BYN — saved as pending, will attach when the CSV row is imported"
    ));
    assert!(stdout.contains("2026-11-02"));
    assert!(stdout.contains("11.51"));

    let script = format!(
        "1\nuser@example.com\npassword123\nupload {}\nreceipts\nexit\n",
        receipt_match_fixture_path()
    );
    let (stdout, _stderr, code) = run_cli_with_db(&["cli"], &script, &db_url);
    assert_eq!(code, Some(0));
    assert!(stdout.contains("Imported 1 expenses"));
    assert!(stdout.contains("Converted 1 expenses to USD"));
    assert!(stdout.contains("Attached 1 pending receipts to matching expenses"));
    assert!(stdout.contains("No pending receipts."));

    cleanup_db(&db_path);
}

#[tokio::test]
async fn cli_receipts_lists_pending() {
    let (db_url, db_path) = temp_db_url();
    let script = format!(
        "2\nuser@example.com\npassword123\nupload {}\nreceipts\nexit\n",
        pdf_fixture_path()
    );
    let (stdout, _stderr, code) = run_cli_with_db(&["cli"], &script, &db_url);
    assert_eq!(code, Some(0));
    assert!(stdout.contains("Date"));
    assert!(stdout.contains("2026-11-02"));
    assert!(stdout.contains("11.51"));
    assert!(stdout.contains("Payment card"));
    cleanup_db(&db_path);
}

#[tokio::test]
async fn cli_reupload_dedup() {
    let (db_url, db_path) = temp_db_url();
    seed_fixture_rates(&db_url).await;

    let script = format!(
        "2\nuser@example.com\npassword123\nupload {}\nexit\n",
        fixture_path()
    );
    let (stdout, _stderr, code) = run_cli_with_db(&["cli"], &script, &db_url);
    assert_eq!(code, Some(0));
    assert!(stdout.contains("Imported 41 expenses"));
    assert!(!stdout.contains("duplicates"));

    let script = format!(
        "1\nuser@example.com\npassword123\nupload {}\nstats\nexit\n",
        fixture_path()
    );
    let (stdout, _stderr, code) = run_cli_with_db(&["cli"], &script, &db_url);
    assert_eq!(code, Some(0));
    assert!(stdout.contains("Imported 0 expenses"));
    assert!(stdout.contains("Skipped 41 duplicates (already imported)"));
    assert!(stdout.contains("Total income"));

    cleanup_db(&db_path);
}

#[tokio::test]
async fn cli_stats_usd_default_with_excluded_caption() {
    let (db_url, db_path) = temp_db_url();
    seed_fixture_rates(&db_url).await;
    let script = format!(
        "2\nuser@example.com\npassword123\nupload {}\nstats\nexit\n",
        fixture_path()
    );
    let (stdout, _stderr, code) = run_cli_with_db(&["cli"], &script, &db_url);
    assert_eq!(code, Some(0));
    assert!(stdout.contains("Converted 40 expenses to USD"));
    assert!(stdout.contains(
        "Expenses for all dates\n(1 expense excluded, no USD amount)\n\nTotal income"
    ));
    assert!(!stdout.contains("All amounts in USD"));
    assert!(stdout.contains("280.90 USD"));
    assert!(stdout.contains("199.47 USD"));
    assert!(stdout.contains("81.43 USD"));
    assert!(!stdout.contains("793.00"));
    assert!(!stdout.contains("559.17"));
    cleanup_db(&db_path);
}

#[tokio::test]
async fn cli_stats_native_mixed_currencies() {
    let (db_url, db_path) = temp_db_url();
    seed_fixture_rates(&db_url).await;
    let script = format!(
        "2\nuser@example.com\npassword123\nupload {}\nstats native\nexit\n",
        fixture_path()
    );
    let (stdout, _stderr, code) = run_cli_with_db(&["cli"], &script, &db_url);
    assert_eq!(code, Some(0));
    assert!(stdout.contains(
        "Mixed currencies (BYN, EUR, USD): showing USD conversion (1 expense excluded, no USD amount)"
    ));
    assert!(stdout.contains("280.90 USD"));
    assert!(stdout.contains("199.47 USD"));
    assert!(stdout.contains("81.43 USD"));
    assert!(!stdout.contains("not comparable"));
    assert!(!stdout.contains("793.00"));
    assert!(!stdout.contains("559.17"));
    assert!(!stdout.contains("233.83"));
    cleanup_db(&db_path);
}

#[tokio::test]
async fn cli_stats_timeline_defaults_to_month() {
    let (db_url, db_path) = temp_db_url();
    seed_fixture_rates(&db_url).await;
    let script = format!(
        "2\nuser@example.com\npassword123\nupload {}\nstats timeline\nexit\n",
        fixture_path()
    );
    let (stdout, _stderr, code) = run_cli_with_db(&["cli"], &script, &db_url);
    assert_eq!(code, Some(0));
    assert!(stdout.contains("(1 expense excluded, no USD amount)"));
    assert!(!stdout.contains("All amounts in USD"));
    assert!(stdout.contains(&timeline_row("2026-04", dec!(180.65), dec!(135.70), 20)));
    assert!(stdout.contains(&timeline_row("2026-05", dec!(100.25), dec!(63.77), 9)));
    assert!(!stdout.contains("2026-04-22"));
    assert!(!stdout.contains(" - 2026"));
    cleanup_db(&db_path);
}

#[tokio::test]
async fn cli_stats_timeline_year_grouping() {
    let (db_url, db_path) = temp_db_url();
    seed_fixture_rates(&db_url).await;
    let script = format!(
        "2\nuser@example.com\npassword123\nupload {}\nstats timeline year\nexit\n",
        fixture_path()
    );
    let (stdout, _stderr, code) = run_cli_with_db(&["cli"], &script, &db_url);
    assert_eq!(code, Some(0));
    assert!(stdout.contains("(1 expense excluded, no USD amount)"));
    assert!(!stdout.contains("All amounts in USD"));
    assert!(stdout.contains(&timeline_row("2026", dec!(280.90), dec!(199.47), 20)));
    assert!(!stdout.contains("2026-04"));
    assert!(!stdout.contains(" - 2026"));
    cleanup_db(&db_path);
}

#[tokio::test]
async fn cli_unconverted_lists_excluded_rows() {
    let (db_url, db_path) = temp_db_url();
    seed_fixture_rates(&db_url).await;
    let script = format!(
        "2\nuser@example.com\npassword123\nupload {}\nunconverted\nstats\nexit\n",
        fixture_path()
    );
    let (stdout, _stderr, code) = run_cli_with_db(&["cli"], &script, &db_url);
    assert_eq!(code, Some(0));
    assert!(stdout.contains("Converted 40 expenses to USD"));
    assert!(stdout.contains("2026-05-01"));
    assert!(stdout.contains("8.40 EUR"));
    assert!(stdout.contains("Online order"));
    assert!(stdout.contains("(1 expense excluded, no USD amount)"));
    assert!(!stdout.contains("No unconverted expenses."));
    cleanup_db(&db_path);
}

#[tokio::test]
async fn cli_unconverted_empty_for_fresh_user() {
    let script = "2\nuser@example.com\npassword123\nunconverted\nexit\n";
    let (stdout, _stderr, code) = run_cli(&["cli"], script);
    assert_eq!(code, Some(0));
    assert!(stdout.contains("No unconverted expenses."));
}

#[test]
fn cli_items_journal_lists_pending_receipts() {
    let script = format!(
        "2\nuser@example.com\npassword123\nupload {}\nitems\nexit\n",
        html_fixture_path()
    );
    let (stdout, _stderr, code) = run_cli(&["cli"], &script);
    assert_eq!(code, Some(0));
    let replies = command_replies(&stdout);
    assert_eq!(replies.len(), 3, "{stdout}");
    assert!(replies[0].starts_with("No matching expense for receipt 2026-09-15, 13.76 BYN"), "{stdout}");
    assert_eq!(
        replies[1],
        "\
Receipts for all dates

2026-09-15  1 receipt  13.76 BYN
     13.76 BYN  Payment card  pending
        1.39 BYN x 1          1.39 BYN  ХЛЕБЦЫ ПОЛОЦКИЕ РЖАН.ЭКСТРУЗИОННЫЕ.80Г
        0.82 BYN x 1          0.82 BYN  МОЛОКО ДЕТ.ДЕПИ 3.2% 250МЛ
        0.82 BYN x 1          0.82 BYN  МОЛОКО ДЕТ.ДЕПИ 3.2% 250МЛ
        2.98 BYN x 1          2.98 BYN  [M] МОЛОКО ПИТ.УЛЬТРАПАСТ.ЯСЬ БЕЛОУС 3.2% 1Л
        2.76 BYN x 1          2.76 BYN  [M] МОЛОКО УЛЬТРАПАСТ.ЯСЬ БЕЛОУС 2.5% 1Л
        4.99 BYN x 1          4.99 BYN  БУМАГА ТУАЛ.СИПТО ВАЙЛЕТ 3-Х СЛ.1*8РУЛ

1 receipt, 6 items, 13.76 BYN (1 pending, 13.76 BYN)"
    );
    assert_eq!(replies[2], "Bye!");
}

#[tokio::test]
async fn cli_items_journal_orders_by_date_and_shows_the_expense() {
    let (db_url, db_path) = temp_db_url();
    seed_rate_for(
        &db_url,
        chrono::NaiveDate::from_ymd_opt(2026, 9, 15).unwrap(),
    )
    .await;
    let csv_path = std::env::temp_dir().join(format!("detally_test_{}.csv", uuid::Uuid::new_v4()));
    std::fs::write(
        &csv_path,
        "date,account,category,amount,currency,converted amount,currency,description\n\
         09/15/2026,Payment card,Food,-13.76,BYN,-13.76,BYN,Sosedi\n",
    )
    .unwrap();
    let script = format!(
        "2\nuser@example.com\npassword123\nupload {}\nupload {}\nupload {}\nitems\nitems 2026-09-15\nexit\n",
        fixture("check3.html"),
        fixture("check4.html"),
        csv_path.display()
    );
    let (stdout, _stderr, code) = run_cli_with_db(&["cli"], &script, &db_url);
    let _ = std::fs::remove_file(&csv_path);
    cleanup_db(&db_path);
    assert_eq!(code, Some(0));
    let replies = command_replies(&stdout);
    assert_eq!(replies.len(), 6, "{stdout}");
    assert_eq!(
        replies[2],
        format!(
            "Imported 1 expenses from {}\nConverted 1 expenses to USD\nAttached 1 pending receipts to matching expenses",
            csv_path.display()
        )
    );
    assert!(replies[3].starts_with(
        "\
Receipts for all dates

2026-08-28  1 receipt  17.37 BYN
     17.37 BYN  Payment card  pending
        2.94 BYN x 1          2.94 BYN  ПЕЧЕНЬЕ ОВС.УМНЫЙ ВЫБОР ВИКТОРИЯ 300Г
        3.94 BYN x 1          3.49 BYN  ПЕЧЕНЬЕ СПАРТАК ВЕСЕННЯЯ РАПСОДИЯ 300Г
       16.99 BYN x 0.644     10.94 BYN  П/Ф ЦЫПЛ.БРОЙЛ.ФИЛЕ ПО-ОСОБЕННОМУ 1КГ

2026-09-15  1 receipt  13.76 BYN
     13.76 BYN  Payment card  Sosedi  Food
        1.39 BYN x 1          1.39 BYN  ХЛЕБЦЫ ПОЛОЦКИЕ РЖАН.ЭКСТРУЗИОННЫЕ.80Г"
    ), "{stdout}");
    assert!(replies[3].ends_with("2 receipts, 9 items, 31.13 BYN (1 pending, 17.37 BYN)"), "{stdout}");
    assert!(!replies[3].contains("13.76 BYN  Payment card  pending"), "{stdout}");
    assert!(replies[4].starts_with("Receipts 2026-09-15\n\n"), "{stdout}");
    assert!(replies[4].contains("\n     13.76 BYN  Payment card  Sosedi  Food\n"), "{stdout}");
    assert!(replies[4].ends_with("1 receipt, 6 items, 13.76 BYN"), "{stdout}");
    assert!(!replies[4].contains("pending"), "{stdout}");
    assert_eq!(replies[5], "Bye!");
}

#[test]
fn cli_items_top_find_and_date_forms() {
    let script = format!(
        "2\nuser@example.com\npassword123\nupload {}\nupload {}\nitems top 3\nitems find МОЛОКО\nitems find zzz\nitems 2026-09-15\nitems from 2026-10-01\nitems top 5 find МОЛОКО\nreceipts\nexit\n",
        fixture("check4.html"),
        fixture("check3.html")
    );
    let (stdout, _stderr, code) = run_cli(&["cli"], &script);
    assert_eq!(code, Some(0));
    let replies = command_replies(&stdout);
    assert_eq!(replies.len(), 10, "{stdout}");
    assert_eq!(
        replies[2],
        "\
Top products for all dates

  Qty  Bought    Amount BYN  Share   Product
0.644       1     10.94 BYN   35.1%  П/Ф ЦЫПЛ.БРОЙЛ.ФИЛЕ ПО-ОСОБЕННОМУ 1КГ
    1       1      4.99 BYN   16.0%  БУМАГА ТУАЛ.СИПТО ВАЙЛЕТ 3-Х СЛ.1*8РУЛ
    1       1      3.49 BYN   11.2%  ПЕЧЕНЬЕ СПАРТАК ВЕСЕННЯЯ РАПСОДИЯ 300Г

Top 3 of 8 products, 19.42 of 31.13 BYN"
    );
    assert_eq!(
        replies[3],
        "\
Items matching \"МОЛОКО\" for all dates

2026-09-15      0.82 BYN x 1          0.82 BYN  МОЛОКО ДЕТ.ДЕПИ 3.2% 250МЛ
2026-09-15      0.82 BYN x 1          0.82 BYN  МОЛОКО ДЕТ.ДЕПИ 3.2% 250МЛ
2026-09-15      2.98 BYN x 1          2.98 BYN  [M] МОЛОКО ПИТ.УЛЬТРАПАСТ.ЯСЬ БЕЛОУС 3.2% 1Л
2026-09-15      2.76 BYN x 1          2.76 BYN  [M] МОЛОКО УЛЬТРАПАСТ.ЯСЬ БЕЛОУС 2.5% 1Л

4 lines, 7.38 BYN"
    );
    assert_eq!(replies[4], "No items matching \"zzz\".");
    assert!(replies[5].starts_with("Receipts 2026-09-15\n\n2026-09-15  1 receipt  13.76 BYN\n"), "{stdout}");
    assert!(replies[5].ends_with("1 receipt, 6 items, 13.76 BYN (1 pending, 13.76 BYN)"), "{stdout}");
    assert!(!replies[5].contains("17.37"), "{stdout}");
    assert_eq!(replies[6], "No receipts from 2026-10-01.");
    assert!(replies[7].starts_with("Top products matching \"МОЛОКО\" for all dates\n\n"), "{stdout}");
    assert!(replies[7].ends_with("3 products, 7.38 BYN"), "{stdout}");
    assert!(replies[8].find("2026-08-28") < replies[8].find("2026-09-15"), "{stdout}");
    assert_eq!(replies[9], "Bye!");
}

#[test]
fn cli_items_errors_keep_the_session() {
    let script = "2\nuser@example.com\npassword123\nitems last\nitems native\nitems top 0\nitems find\nitems week from 2026-01-01\nitems\nhelp\nexit\n";
    let (stdout, _stderr, code) = run_cli(&["cli"], script);
    assert_eq!(code, Some(0));
    let replies = command_replies(&stdout);
    assert_eq!(replies[0], "Error: 'last' requires a period: day, week, month or year", "{stdout}");
    assert_eq!(replies[1], "Error: unknown items option 'native'");
    assert_eq!(replies[2], "Error: 'top' requires a positive number");
    assert_eq!(replies[3], "Error: 'find' requires text");
    assert_eq!(replies[4], "Error: a period cannot be combined with 'from' or 'to'");
    assert_eq!(replies[5], "No receipts for all dates.");
    assert!(replies[6].contains("\n  items [PERIOD]"), "{stdout}");
    assert!(replies[6].contains("\nPERIOD   day, week, month, year, with 'last' in front"), "{stdout}");
    assert!(replies[6].contains("\nnative   stats shows USD by default"), "{stdout}");
    assert!(replies[6].contains("\n\nExamples:\n"), "{stdout}");
    assert_eq!(replies[7], "Bye!");
}

#[tokio::test]
async fn cli_stats_bare_date() {
    let (db_url, db_path) = temp_db_url();
    seed_fixture_rates(&db_url).await;
    let script = format!(
        "2\nuser@example.com\npassword123\nupload {}\nstats 2026-04-22 native\nexit\n",
        fixture_path()
    );
    let (stdout, _stderr, code) = run_cli_with_db(&["cli"], &script, &db_url);
    assert_eq!(code, Some(0));
    let replies = command_replies(&stdout);
    assert!(replies[1].starts_with("Expenses 2026-04-22\n\n"), "{stdout}");
    assert!(replies[1].contains("100.00 BYN"), "{stdout}");
    assert!(replies[1].contains("50.57 BYN"), "{stdout}");
    assert!(replies[1].contains("49.43 BYN"), "{stdout}");
    assert!(replies[1].contains("32.57 BYN"), "{stdout}");
    assert!(replies[1].contains("18.00 BYN"), "{stdout}");
    assert!(!replies[1].contains("83.00"), "{stdout}");
    assert!(!replies[1].contains("21.45"), "{stdout}");
    cleanup_db(&db_path);
}
