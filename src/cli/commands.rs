use std::collections::HashMap;
use std::iter::Peekable;
use std::path::{Path, PathBuf};
use std::str::SplitWhitespace;

use chrono::NaiveDate;
use uuid::Uuid;

use crate::common::error::{AppError, AppResult};
use crate::common::models::{Expense, ReceiptStatus};
use crate::common::services::analytics_service::{AmountKind, GroupBy};
use crate::common::services::expense_service::{self, UploadOutcome};
use crate::common::services::usd_conversion::ConversionReport;
use crate::common::services::{analytics_service, receipt_service};
use crate::common::state::AppState;

use super::views;

#[derive(Debug)]
pub enum Command {
    Upload {
        path: String,
    },
    Stats {
        view: Option<StatsView>,
        kind: AmountKind,
        from: Option<NaiveDate>,
        to: Option<NaiveDate>,
    },
    Items {
        top: Option<usize>,
        find: Option<String>,
        from: Option<NaiveDate>,
        to: Option<NaiveDate>,
    },
    Receipts,
    Unconverted,
    Help,
    Exit,
}

#[derive(Debug)]
pub enum StatsView {
    Summary,
    Category,
    Account,
    Timeline { group_by: GroupBy },
}

#[derive(Debug)]
pub enum Outcome {
    Output(String),
    Exit,
}

pub fn parse_command(line: &str, today: NaiveDate) -> AppResult<Command> {
    let line = line.trim();
    if line.is_empty() {
        return Err(AppError::BadRequest("empty command".into()));
    }

    let (verb, rest) = match line.split_once(char::is_whitespace) {
        Some((verb, rest)) => (verb, rest.trim()),
        None => (line, ""),
    };

    match verb {
        "upload" => {
            if rest.is_empty() {
                return Err(AppError::BadRequest("usage: upload <path|url|folder>".into()));
            }
            Ok(Command::Upload {
                path: rest.to_string(),
            })
        }
        "stats" => parse_stats(rest, today),
        "items" => parse_items(rest, today),
        "receipts" => Ok(Command::Receipts),
        "unconverted" => Ok(Command::Unconverted),
        "help" => Ok(Command::Help),
        "exit" | "quit" => Ok(Command::Exit),
        other => Err(AppError::BadRequest(format!(
            "unknown command '{other}', type 'help' for usage"
        ))),
    }
}

fn parse_stats(rest: &str, today: NaiveDate) -> AppResult<Command> {
    let mut view: Option<StatsView> = None;
    let mut kind: Option<AmountKind> = None;
    let mut dates = DateRange::default();

    let mut tokens = rest.split_whitespace().peekable();
    while let Some(token) = tokens.next() {
        if dates.accept(&mut tokens, token)? {
            continue;
        }
        match token {
            "summary" | "category" | "account" => {
                if view.is_some() {
                    return Err(AppError::BadRequest("duplicate stats view".into()));
                }
                view = Some(match token {
                    "summary" => StatsView::Summary,
                    "category" => StatsView::Category,
                    _ => StatsView::Account,
                });
            }
            "timeline" => {
                if view.is_some() {
                    return Err(AppError::BadRequest("duplicate stats view".into()));
                }
                let group_by = match tokens.peek().copied().and_then(GroupBy::parse) {
                    Some(group_by) => {
                        tokens.next();
                        group_by
                    }
                    None => GroupBy::Month,
                };
                view = Some(StatsView::Timeline { group_by });
            }
            "native" => {
                if kind.is_some() {
                    return Err(AppError::BadRequest("duplicate 'native'".into()));
                }
                kind = Some(AmountKind::Native);
            }
            other => {
                return Err(AppError::BadRequest(format!(
                    "unknown stats option '{other}'"
                )));
            }
        }
    }

    let (from, to) = dates.finish(today)?;

    Ok(Command::Stats {
        view,
        kind: kind.unwrap_or(AmountKind::Usd),
        from,
        to,
    })
}

const DEFAULT_TOP: usize = 10;

fn parse_items(rest: &str, today: NaiveDate) -> AppResult<Command> {
    let (options, find) = match split_find(rest) {
        Some((_, "")) => {
            return Err(AppError::BadRequest("'find' requires text".into()));
        }
        Some((options, text)) => (options, Some(text.to_string())),
        None => (rest, None),
    };

    let mut dates = DateRange::default();
    let mut limit = DEFAULT_TOP;
    let mut rank = false;
    let mut tokens = options.split_whitespace().peekable();
    while let Some(token) = tokens.next() {
        if dates.accept(&mut tokens, token)? {
            continue;
        }
        if token != "top" {
            return Err(AppError::BadRequest(format!(
                "unknown items option '{token}'"
            )));
        }
        if rank {
            return Err(AppError::BadRequest("duplicate 'top'".into()));
        }
        rank = true;
        if let Some(next) = tokens.next_if(|next| next.bytes().all(|b| b.is_ascii_digit())) {
            limit = next
                .parse::<usize>()
                .ok()
                .filter(|limit| *limit > 0)
                .ok_or_else(|| {
                    AppError::BadRequest("'top' requires a positive number".into())
                })?;
        }
    }

    let (from, to) = dates.finish(today)?;
    Ok(Command::Items {
        top: rank.then_some(limit),
        find,
        from,
        to,
    })
}

fn split_find(rest: &str) -> Option<(&str, &str)> {
    let mut offset = 0;
    for part in rest.split_inclusive(char::is_whitespace) {
        if part.trim_end() == "find" {
            return Some((&rest[..offset], rest[offset + part.len()..].trim()));
        }
        offset += part.len();
    }
    None
}

#[derive(Default)]
struct DateRange {
    unit: Option<GroupBy>,
    last: bool,
    day: Option<NaiveDate>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
}

impl DateRange {
    fn accept(
        &mut self,
        tokens: &mut Peekable<SplitWhitespace<'_>>,
        token: &str,
    ) -> AppResult<bool> {
        if let Some(unit) = GroupBy::parse(token) {
            self.claim_period(token)?;
            self.unit = Some(unit);
            return Ok(true);
        }
        match token {
            "last" => {
                if self.last {
                    return Err(AppError::BadRequest("duplicate 'last'".into()));
                }
                self.last = true;
                Ok(true)
            }
            "from" | "to" => {
                let value = tokens.next().ok_or_else(|| {
                    AppError::BadRequest(format!("'{token}' requires a date YYYY-MM-DD"))
                })?;
                let date = parse_date(value)?;
                let slot = if token == "from" {
                    &mut self.from
                } else {
                    &mut self.to
                };
                if slot.is_some() {
                    return Err(AppError::BadRequest(format!("duplicate '{token}'")));
                }
                *slot = Some(date);
                Ok(true)
            }
            _ if token.starts_with(|c: char| c.is_ascii_digit()) => {
                let date = parse_date(token)?;
                self.claim_period(token)?;
                self.day = Some(date);
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn claim_period(&self, token: &str) -> AppResult<()> {
        if self.unit.is_some() || self.day.is_some() {
            return Err(AppError::BadRequest(format!("duplicate period '{token}'")));
        }
        Ok(())
    }

    fn finish(self, today: NaiveDate) -> AppResult<(Option<NaiveDate>, Option<NaiveDate>)> {
        if self.last && self.unit.is_none() {
            return Err(AppError::BadRequest(
                "'last' requires a period: day, week, month or year".into(),
            ));
        }
        let period = self.unit.is_some() || self.day.is_some();
        if period && (self.from.is_some() || self.to.is_some()) {
            return Err(AppError::BadRequest(
                "a period cannot be combined with 'from' or 'to'".into(),
            ));
        }
        if let Some(day) = self.day {
            return Ok((Some(day), Some(day)));
        }
        if let Some(unit) = self.unit {
            let (from, to) = analytics_service::period_bounds(unit, self.last, today)?;
            return Ok((Some(from), Some(to)));
        }
        Ok((self.from, self.to))
    }
}

fn parse_date(value: &str) -> AppResult<NaiveDate> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|_| {
        AppError::BadRequest(format!(
            "invalid date '{value}', expected format YYYY-MM-DD"
        ))
    })
}

const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Default)]
struct FolderFiles {
    files: Vec<PathBuf>,
    subfolders: usize,
}

fn folder_files(dir: &Path) -> std::io::Result<FolderFiles> {
    let entries = std::fs::read_dir(dir)?;
    let mut listed = FolderFiles::default();
    for entry in entries {
        let path = entry?.path();
        if path.is_dir() {
            listed.subfolders += 1;
        } else if path.is_file() && !is_dot_file(&path) {
            listed.files.push(path);
        }
    }
    listed.files.sort_by(|a, b| {
        is_csv(a)
            .cmp(&is_csv(b))
            .then_with(|| a.file_name().cmp(&b.file_name()))
    });
    Ok(listed)
}

fn is_dot_file(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with('.'))
}

fn is_csv(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("csv"))
}

fn expand_home(path: &str, home: &Path) -> PathBuf {
    let Some(rest) = path.strip_prefix('~') else {
        return PathBuf::from(path);
    };
    match rest.strip_prefix('/') {
        Some(relative) => home.join(relative),
        None if rest.is_empty() => home.to_path_buf(),
        None => PathBuf::from(path),
    }
}

fn local_path(path: &str) -> PathBuf {
    std::env::home_dir().map_or_else(|| PathBuf::from(path), |home| expand_home(path, &home))
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

async fn import_folder(
    state: &AppState,
    user_id: Uuid,
    dir: &Path,
    shown: &str,
    progress: &mut dyn FnMut(&str) -> AppResult<()>,
) -> AppResult<String> {
    let listed = folder_files(dir)
        .map_err(|e| AppError::BadRequest(format!("cannot read '{shown}': {e}")))?;
    if listed.files.is_empty() {
        return Ok(views::render_folder_header(shown, 0, listed.subfolders));
    }
    let total = listed.files.len();
    progress(&views::render_folder_header(
        shown,
        total,
        listed.subfolders,
    ))?;
    let mut report = views::FolderReport {
        files: total,
        ..Default::default()
    };
    for (index, file) in listed.files.iter().enumerate() {
        let name = file_name(file);
        let typed = Path::new(shown).join(&name);
        match import_file(state, user_id, file, &typed).await {
            Ok((outcome, conversion)) => {
                record(&mut report, &outcome, &conversion);
                progress(&views::folder_file_line(&name, &outcome))?;
            }
            Err(e) if matches!(e, AppError::BadRequest(_)) => {
                report.not_imported += 1;
                progress(&views::folder_failure_line(&name, &e))?;
            }
            Err(e) => {
                progress(&views::folder_stop_line(&name, index + 1, total))?;
                return Err(e);
            }
        }
    }
    progress("")?;
    Ok(views::render_folder_summary(&report))
}

async fn import_file(
    state: &AppState,
    user_id: Uuid,
    file: &Path,
    shown: &Path,
) -> AppResult<(UploadOutcome, ConversionReport)> {
    let unreadable =
        |e: std::io::Error| AppError::BadRequest(format!("cannot read '{}': {e}", shown.display()));
    let size = std::fs::metadata(file).map_err(unreadable)?.len();
    if size > MAX_FILE_BYTES {
        return Err(AppError::BadRequest(format!(
            "file is larger than {} MiB",
            MAX_FILE_BYTES / 1024 / 1024
        )));
    }
    let data = std::fs::read(file).map_err(unreadable)?;
    expense_service::import_bytes(state, user_id, &data).await
}

fn record(
    report: &mut views::FolderReport,
    outcome: &UploadOutcome,
    conversion: &ConversionReport,
) {
    match outcome {
        UploadOutcome::Receipt(receipt) => match receipt.status {
            ReceiptStatus::Duplicate => report.duplicates += 1,
            ReceiptStatus::Attached | ReceiptStatus::Pending => report.receipts += 1,
        },
        UploadOutcome::Csv(import) => {
            report.expenses += import.imported;
            if import.imported == 0 && import.duplicates > 0 {
                report.duplicates += 1;
            }
        }
    }
    report.converted += conversion.converted;
    report.skipped = conversion.skipped;
}

pub async fn execute(
    state: &AppState,
    user_id: Uuid,
    command: &Command,
    progress: &mut dyn FnMut(&str) -> AppResult<()>,
) -> AppResult<Outcome> {
    match command {
        Command::Upload { path } => {
            // documented routing: only http(s) prefixes are urls, anything else
            // (file:// included) is a local path
            let is_url = path.starts_with("http://") || path.starts_with("https://");
            let (outcome, conversion) = if is_url {
                expense_service::import_url(state, user_id, path).await?
            } else {
                let local = local_path(path);
                if local.is_dir() {
                    let summary = import_folder(state, user_id, &local, path, progress).await?;
                    return Ok(Outcome::Output(summary));
                }
                import_file(state, user_id, &local, Path::new(path)).await?
            };
            let output = match outcome {
                UploadOutcome::Receipt(receipt) => {
                    let mut output = match receipt.status {
                        ReceiptStatus::Attached => format!(
                            "Receipt {}, {} {}, {} items attached to matching expense",
                            receipt.date, receipt.total, receipt.currency, receipt.item_count
                        ),
                        ReceiptStatus::Pending => format!(
                            "No matching expense for receipt {}, {} {} — saved as pending, will attach when the CSV row is imported",
                            receipt.date, receipt.total, receipt.currency
                        ),
                        ReceiptStatus::Duplicate => {
                            let suffix = if receipt.expense_id.is_some() {
                                " (attached to an expense)"
                            } else {
                                " (still pending)"
                            };
                            format!(
                                "Receipt already uploaded: {}, {} {}{}",
                                receipt.date, receipt.total, receipt.currency, suffix
                            )
                        }
                    };
                    if conversion.converted > 0 {
                        output.push_str(&format!(
                            "\nConverted {} expenses to USD",
                            conversion.converted
                        ));
                    }
                    output
                }
                UploadOutcome::Csv(import_report) => {
                    let mut output = format!(
                        "Imported {} expenses from {path}\nConverted {} expenses to USD",
                        import_report.imported, conversion.converted
                    );
                    if conversion.skipped > 0 {
                        output.push_str(&format!(
                            ", {} left unconverted (will retry on next upload)",
                            conversion.skipped
                        ));
                    }
                    if import_report.duplicates > 0 {
                        output.push_str(&format!(
                            "\nSkipped {} duplicates (already imported)",
                            import_report.duplicates
                        ));
                    }
                    if import_report.receipts_attached > 0 {
                        output.push_str(&format!(
                            "\nAttached {} pending receipts to matching expenses",
                            import_report.receipts_attached
                        ));
                    }
                    output
                }
            };
            Ok(Outcome::Output(output))
        }
        Command::Stats {
            view,
            kind,
            from,
            to,
        } => {
            let expenses =
                expense_service::get_user_expenses(state, user_id, *from, *to, None).await?;
            if expenses.is_empty() {
                return Ok(Outcome::Output(format!(
                    "No expenses {}.",
                    views::range_label(*from, *to)
                )));
            }
            let currencies: std::collections::BTreeSet<&str> =
                expenses.iter().map(|e| e.currency.as_str()).collect();
            let mixed_native = *kind == AmountKind::Native && currencies.len() > 1;
            let kind = if mixed_native { AmountKind::Usd } else { *kind };
            let currency = match kind {
                AmountKind::Usd => "USD",
                AmountKind::Native => currencies.first().copied().unwrap_or("USD"),
            };
            let rendered = match view {
                None => format!(
                    "{}\n\n{}",
                    views::render_summary(&analytics_service::summary(&expenses, kind), currency),
                    views::render_categories(
                        &analytics_service::by_category(&expenses, kind),
                        currency,
                    )
                ),
                Some(StatsView::Summary) => views::render_summary(
                    &analytics_service::summary(&expenses, kind),
                    currency,
                ),
                Some(StatsView::Category) => views::render_categories(
                    &analytics_service::by_category(&expenses, kind),
                    currency,
                ),
                Some(StatsView::Account) => views::render_accounts(
                    &analytics_service::by_account(&expenses, kind),
                    currency,
                ),
                Some(StatsView::Timeline { group_by }) => views::render_timeline(
                    &analytics_service::timeline(&expenses, *group_by, kind),
                    currency,
                ),
            };
            let mut header = format!("Expenses {}", views::range_label(*from, *to));
            if let Some(caption) = views::stats_caption(&expenses, kind, mixed_native) {
                header.push_str(&format!("\n{caption}"));
            }
            Ok(Outcome::Output(format!("{header}\n\n{rendered}")))
        }
        Command::Items {
            top,
            find,
            from,
            to,
        } => {
            let receipts = receipt_service::list_receipts(state, user_id, *from, *to).await?;
            if receipts.is_empty() {
                return Ok(Outcome::Output(format!(
                    "No receipts {}.",
                    views::range_label(*from, *to)
                )));
            }
            let needle = find.as_deref();
            if let Some(limit) = top {
                let ranking = analytics_service::top_products(&receipts, needle, *limit);
                if ranking.products.is_empty() {
                    return Ok(Outcome::Output(format!(
                        "No items matching \"{}\".",
                        needle.unwrap_or_default()
                    )));
                }
                return Ok(Outcome::Output(views::render_top_products(
                    &ranking, needle, *from, *to,
                )));
            }
            let Some(needle) = needle else {
                let expenses =
                    expense_service::get_user_expenses(state, user_id, None, None, None).await?;
                let expenses: HashMap<Uuid, &Expense> =
                    expenses.iter().map(|e| (e.id, e)).collect();
                let journal = analytics_service::journal(&receipts);
                return Ok(Outcome::Output(views::render_item_journal(
                    &journal, &expenses, *from, *to,
                )));
            };
            let found = analytics_service::find_items(&receipts, needle);
            if found.lines.is_empty() {
                return Ok(Outcome::Output(format!(
                    "No items matching \"{needle}\"."
                )));
            }
            Ok(Outcome::Output(views::render_found_items(
                &found, needle, *from, *to,
            )))
        }
        Command::Receipts => {
            let receipts = receipt_service::list_pending_receipts(state, user_id).await?;
            if receipts.is_empty() {
                return Ok(Outcome::Output("No pending receipts.".into()));
            }
            Ok(Outcome::Output(views::render_pending_receipts(&receipts)))
        }
        Command::Unconverted => {
            let expenses = expense_service::list_unconverted(state, user_id).await?;
            if expenses.is_empty() {
                return Ok(Outcome::Output("No unconverted expenses.".into()));
            }
            Ok(Outcome::Output(views::render_unconverted(&expenses)))
        }
        Command::Help => Ok(Outcome::Output(views::render_help())),
        Command::Exit => Ok(Outcome::Exit),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::config::Config;
    use crate::common::models::UpdateExpenseRequest;
    use crate::common::services::auth_service;
    use crate::common::services::usd_conversion;
    use rust_decimal::dec;

    fn parse(line: &str) -> AppResult<Command> {
        parse_command(line, NaiveDate::from_ymd_opt(2026, 9, 15).unwrap())
    }

    fn date(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    async fn test_state() -> AppState {
        AppState::from_config(&Config {
            jwt_secret: "test_secret".into(),
            jwt_expires_in: 3600,
            port: 0,
            database_url: "sqlite::memory:".into(),
        })
        .await
        .unwrap()
    }

    async fn registered_state() -> (AppState, Uuid) {
        let state = test_state().await;
        let (_token, user) = auth_service::register(
            &state,
            "user@example.com".into(),
            "password123".into(),
            &state.jwt_secret,
            state.jwt_expires_in,
        )
        .await
        .unwrap();
        (state, user.id)
    }

    const OVERVIEW_CSV: &str = "\
date,account,category,amount,currency,converted amount,currency,description
4/22/2026,Cash,Food,-50,BYN,-50,BYN,
4/22/2026,Cash,Deposits,100,BYN,100,BYN,
5/1/2026,Cash,Food,-30,BYN,-30,BYN,
";

    const MIXED_CSV: &str = "\
date,account,category,amount,currency,converted amount,currency,description
4/22/2026,Cash,Food,-50,BYN,-50,BYN,
5/1/2026,Cash,Food,-25,EUR,-25,EUR,
";

    async fn import_unconverted(state: &AppState, user_id: Uuid, csv: &str) {
        usd_conversion::seed_usd_rates_for(state, csv, dec!(2.5)).await;
        expense_service::import_csv(state, user_id, csv)
            .await
            .unwrap();
    }

    async fn import_converted(state: &AppState, user_id: Uuid, csv: &str) {
        import_unconverted(state, user_id, csv).await;
        usd_conversion::convert_to_usd(state, user_id)
            .await
            .unwrap();
    }

    #[test]
    fn test_parse_upload() {
        let cmd = parse("upload /tmp/my data.csv").unwrap();
        assert!(matches!(cmd, Command::Upload { path } if path == "/tmp/my data.csv"));
    }

    #[test]
    fn test_parse_upload_without_path() {
        let usage = "bad request: usage: upload <path|url|folder>";
        assert_eq!(parse("upload").unwrap_err().to_string(), usage);
        assert_eq!(parse("upload   ").unwrap_err().to_string(), usage);
    }

    #[test]
    fn test_parse_stats_defaults() {
        let cmd = parse("stats").unwrap();
        assert!(matches!(
            cmd,
            Command::Stats {
                view: None,
                kind: AmountKind::Usd,
                from: None,
                to: None
            }
        ));
    }

    #[test]
    fn test_parse_stats_views() {
        assert!(matches!(
            parse("stats summary").unwrap(),
            Command::Stats {
                view: Some(StatsView::Summary),
                ..
            }
        ));
        assert!(matches!(
            parse("stats category").unwrap(),
            Command::Stats {
                view: Some(StatsView::Category),
                ..
            }
        ));
        assert!(matches!(
            parse("stats account").unwrap(),
            Command::Stats {
                view: Some(StatsView::Account),
                ..
            }
        ));
    }

    #[test]
    fn test_parse_stats_timeline_periods() {
        for (line, expected) in [
            ("stats timeline", GroupBy::Month),
            ("stats timeline day", GroupBy::Day),
            ("stats timeline week", GroupBy::Week),
            ("stats timeline month", GroupBy::Month),
            ("stats timeline year", GroupBy::Year),
        ] {
            let cmd = parse(line).unwrap();
            assert!(
                matches!(
                    cmd,
                    Command::Stats {
                        view: Some(StatsView::Timeline { group_by }),
                        kind: AmountKind::Usd,
                        ..
                    } if group_by == expected
                ),
                "expected group_by {expected:?} for '{line}'"
            );
        }
    }

    #[test]
    fn test_parse_stats_timeline_period_not_eaten_by_modifiers() {
        let cmd = parse("stats timeline native from 2026-04-01 to 2026-04-30").unwrap();
        assert!(matches!(
            cmd,
            Command::Stats {
                view: Some(StatsView::Timeline {
                    group_by: GroupBy::Month
                }),
                kind: AmountKind::Native,
                from: Some(_),
                to: Some(_),
            }
        ));
    }

    #[test]
    fn test_parse_stats_native_positions() {
        for line in [
            "stats native",
            "stats native summary",
            "stats summary native",
            "stats native from 2026-04-01 to 2026-04-30",
            "stats from 2026-04-01 native to 2026-04-30",
            "stats native timeline",
            "stats native timeline month",
            "stats timeline year native",
        ] {
            let cmd = parse(line).unwrap();
            assert!(
                matches!(cmd, Command::Stats { kind: AmountKind::Native, .. }),
                "expected native kind for '{line}'"
            );
        }
    }

    #[test]
    fn test_parse_duplicate_native() {
        let err = parse("stats native summary native").unwrap_err();
        assert!(err.to_string().contains("duplicate 'native'"));
    }

    #[test]
    fn test_parse_stats_dates() {
        let cmd = parse("stats from 2026-04-01 to 2026-04-30").unwrap();
        assert!(matches!(
            cmd,
            Command::Stats { view: None, from: Some(f), to: Some(t), .. }
                if f == NaiveDate::from_ymd_opt(2026, 4, 1).unwrap()
                    && t == NaiveDate::from_ymd_opt(2026, 4, 30).unwrap()
        ));

        let cmd = parse("stats summary to 2026-04-30 from 2026-04-01").unwrap();
        assert!(matches!(
            cmd,
            Command::Stats {
                from: Some(_),
                to: Some(_),
                ..
            }
        ));
    }

    #[test]
    fn test_parse_invalid_date() {
        let err = parse("stats from 01-04-2026").unwrap_err();
        assert!(err.to_string().contains("invalid date"));
    }

    #[test]
    fn test_parse_from_without_value() {
        let err = parse("stats from").unwrap_err();
        assert!(err.to_string().contains("requires a date"));
    }

    #[test]
    fn test_parse_stats_period_words() {
        for (line, from, to) in [
            ("stats week", "2026-09-14", "2026-09-20"),
            ("stats last week", "2026-09-07", "2026-09-13"),
            ("stats last month native", "2026-08-01", "2026-08-31"),
            ("stats native week", "2026-09-14", "2026-09-20"),
            ("stats 2026-12-10", "2026-12-10", "2026-12-10"),
        ] {
            let cmd = parse(line).unwrap();
            assert!(
                matches!(cmd, Command::Stats { from: Some(f), to: Some(t), .. } if f == date(from) && t == date(to)),
                "unexpected bounds for '{line}'"
            );
        }
        assert!(matches!(
            parse("stats summary week").unwrap(),
            Command::Stats {
                view: Some(StatsView::Summary),
                ..
            }
        ));
        assert!(matches!(
            parse("stats native week").unwrap(),
            Command::Stats {
                kind: AmountKind::Native,
                ..
            }
        ));
    }

    #[test]
    fn test_parse_stats_timeline_keeps_its_unit_and_takes_a_period() {
        let cmd = parse("stats timeline week").unwrap();
        assert!(matches!(
            cmd,
            Command::Stats {
                view: Some(StatsView::Timeline {
                    group_by: GroupBy::Week
                }),
                from: None,
                to: None,
                ..
            }
        ));

        let cmd = parse("stats timeline last week").unwrap();
        assert!(matches!(
            cmd,
            Command::Stats {
                view: Some(StatsView::Timeline {
                    group_by: GroupBy::Month
                }),
                from: Some(f),
                to: Some(t),
                ..
            } if f == date("2026-09-07") && t == date("2026-09-13")
        ));
    }

    #[test]
    fn test_parse_stats_period_errors() {
        for (line, message) in [
            ("stats last", "'last' requires a period: day, week, month or year"),
            (
                "stats timeline week last",
                "'last' requires a period: day, week, month or year"
            ),
            (
                "stats week from 2026-01-01",
                "a period cannot be combined with 'from' or 'to'"
            ),
            (
                "stats from 2026-01-01 week",
                "a period cannot be combined with 'from' or 'to'"
            ),
            ("stats week month", "duplicate period 'month'"),
            ("stats 5", "invalid date '5', expected format YYYY-MM-DD"),
        ] {
            assert!(
                parse(line).unwrap_err().to_string().contains(message),
                "expected '{message}' for '{line}'"
            );
        }
    }

    #[test]
    fn test_parse_items_forms() {
        assert!(matches!(parse("items").unwrap(), Command::Items { top: None, find: None, from: None, to: None }));
        for (line, from, to) in [
            ("items week", "2026-09-14", "2026-09-20"),
            ("items last week", "2026-09-07", "2026-09-13"),
            ("items 2026-12-10", "2026-12-10", "2026-12-10"),
            ("items top 2026-12-10", "2026-12-10", "2026-12-10"),
            ("items from 2026-12-01 to 2026-12-31", "2026-12-01", "2026-12-31"),
            ("items top 3 from 2026-12-01", "2026-12-01", ""),
            ("items to 2026-12-31 find молоко", "", "2026-12-31"),
        ] {
            let from = (!from.is_empty()).then(|| date(from));
            let to = (!to.is_empty()).then(|| date(to));
            assert!(matches!(parse(line).unwrap(), Command::Items { from: f, to: t, .. } if f == from && t == to), "{line}");
        }
        assert!(matches!(parse("items top").unwrap(), Command::Items { top: Some(10), .. }));
        assert!(matches!(parse("items top 5").unwrap(), Command::Items { top: Some(5), .. }));
        assert!(matches!(parse("items week find   молоко  ").unwrap(), Command::Items { find, .. } if find.as_deref() == Some("молоко")));
        assert!(matches!(parse("items find молоко top").unwrap(), Command::Items { find, top: None, .. } if find.as_deref() == Some("молоко top")));
        assert!(matches!(parse("items top 5 find молоко").unwrap(), Command::Items { top: Some(5), find, .. } if find.as_deref() == Some("молоко")));
        assert!(matches!(parse("items find молоко 3.2%").unwrap(), Command::Items { find, .. } if find.as_deref() == Some("молоко 3.2%")));
    }

    #[test]
    fn test_parse_items_order_independence() {
        let expected = parse("items last month top 5").unwrap();
        assert_eq!(format!("{expected:?}"), format!("{:?}", parse("items top 5 last month").unwrap()));
        assert_eq!(format!("{expected:?}"), format!("{:?}", parse("items month top 5 last").unwrap()));
    }

    #[test]
    fn test_parse_items_errors() {
        for (line, message) in [
            ("items last", "'last' requires a period: day, week, month or year"),
            ("items week from 2026-01-01", "a period cannot be combined with 'from' or 'to'"),
            ("items week week", "duplicate period 'week'"),
            ("items 2026-12-10 week", "duplicate period 'week'"),
            ("items last last", "duplicate 'last'"),
            ("items top top", "duplicate 'top'"),
            ("items top 0", "'top' requires a positive number"),
            ("items top 99999999999999999999", "'top' requires a positive number"),
            ("items top abc", "unknown items option 'abc'"),
            ("items native", "unknown items option 'native'"),
            ("items find", "'find' requires text"),
            ("items find   ", "'find' requires text"),
            ("items top 3 find", "'find' requires text"),
            ("items 2026-13-01", "invalid date '2026-13-01', expected format YYYY-MM-DD"),
            ("items top abc find x", "unknown items option 'abc'"),
        ] {
            assert!(parse(line).unwrap_err().to_string().contains(message), "expected '{message}' for '{line}'");
        }
    }

    #[test]
    fn test_parse_duplicate_view() {
        assert!(parse("stats summary category").is_err());
        assert!(parse("stats timeline summary").is_err());
    }

    #[test]
    fn test_parse_unknown() {
        let err = parse("foobar").unwrap_err();
        assert!(err.to_string().contains("unknown command 'foobar'"));
        assert!(parse("").is_err());
        assert!(matches!(parse("help").unwrap(), Command::Help));
        assert!(matches!(parse("exit").unwrap(), Command::Exit));
        assert!(matches!(parse("quit").unwrap(), Command::Exit));
    }

    struct TempFolder(PathBuf);

    impl TempFolder {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("detally_test_{}", Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &str {
            self.0.to_str().unwrap()
        }

        fn write(&self, name: &str, content: &str) {
            let path = self.0.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }

        fn mkdir(&self, name: &str) {
            std::fs::create_dir_all(self.0.join(name)).unwrap();
        }

        fn copy_fixture(&self, name: &str, fixture: &str) {
            let path = self.0.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::copy(Path::new("tests/fixtures").join(fixture), path).unwrap();
        }
    }

    impl Drop for TempFolder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn names(files: &[PathBuf]) -> Vec<String> {
        files
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn test_folder_files_lists_files_by_name_csv_last() {
        let folder = TempFolder::new();
        for name in ["b.html", "a.txt", "z.CSV", "m.csv", "10.jpg", "9.jpg"] {
            folder.write(name, "x");
        }
        let listed = folder_files(&folder.0).unwrap();
        assert_eq!(listed.subfolders, 0);
        assert_eq!(
            names(&listed.files),
            ["10.jpg", "9.jpg", "a.txt", "b.html", "m.csv", "z.CSV"]
        );
    }

    #[test]
    fn test_folder_files_skips_dot_files_and_counts_subfolders() {
        let folder = TempFolder::new();
        folder.write(".DS_Store", "x");
        folder.write(".hidden.html", "x");
        folder.write("a.html", "x");
        folder.write("sub/inner.html", "x");
        folder.mkdir("empty");
        let listed = folder_files(&folder.0).unwrap();
        assert_eq!(names(&listed.files), ["a.html"]);
        assert_eq!(listed.subfolders, 2);
    }

    #[test]
    fn test_folder_files_missing_folder() {
        let err = folder_files(Path::new("/nonexistent/dir")).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn test_expand_home() {
        let home = Path::new("/home/alex");
        assert_eq!(expand_home("~/receipts", home), Path::new("/home/alex/receipts"));
        assert_eq!(expand_home("~", home), Path::new("/home/alex"));
        assert_eq!(expand_home("~/", home), Path::new("/home/alex"));
        assert_eq!(expand_home("receipts", home), Path::new("receipts"));
        assert_eq!(expand_home("~alex/receipts", home), Path::new("~alex/receipts"));
        assert_eq!(expand_home("a~/b", home), Path::new("a~/b"));
    }

    fn line(name: &str, text: &str) -> String {
        format!("{name:<24}  {text}")
    }

    async fn upload_folder(
        state: &AppState,
        user_id: Uuid,
        dir: &str,
    ) -> (Vec<String>, AppResult<Outcome>) {
        let lines = std::cell::RefCell::new(Vec::new());
        let command = parse(&format!("upload {dir}")).unwrap();
        let result = execute(
            state,
            user_id,
            &command,
            &mut |text| {
                lines.borrow_mut().push(text.to_string());
                Ok(())
            },
        )
        .await;
        (lines.into_inner(), result)
    }

    async fn upload_folder_ok(
        state: &AppState,
        user_id: Uuid,
        dir: &str,
    ) -> (Vec<String>, String) {
        let (lines, result) = upload_folder(state, user_id, dir).await;
        match result.unwrap() {
            Outcome::Output(summary) => (lines, summary),
            Outcome::Exit => panic!("expected output"),
        }
    }

    fn receipts_folder() -> TempFolder {
        let folder = TempFolder::new();
        folder.copy_fixture("check3.html", "check3.html");
        folder.copy_fixture("check4.html", "check4.html");
        folder.copy_fixture("monefy.csv", "monefy.csv");
        folder.write("notes.txt", "not a receipt");
        folder
    }

    #[tokio::test]
    async fn test_execute_upload_folder_imports_every_file_csv_last() {
        let (state, user_id) = registered_state().await;
        usd_conversion::seed_usd_rates(&state, dec!(2.8230)).await;
        let folder = receipts_folder();
        let dir = folder.path();
        let (lines, summary) = upload_folder_ok(&state, user_id, dir).await;
        assert_eq!(
            lines,
            [
                format!("Importing 4 files from {dir}"),
                line("check3.html", "receipt 2026-09-15, 13.76 BYN, 6 items, pending"),
                line("check4.html", "receipt 2026-08-28, 17.37 BYN, 3 items, pending"),
                line(
                    "notes.txt",
                    "not imported: expected at least 8 columns, got 1"
                ),
                line("monefy.csv", "41 expenses imported"),
                String::new(),
            ]
        );
        assert!(
            summary.contains(
                "4 files: 2 receipts imported, 41 expenses imported, 1 file not imported"
            ),
            "{summary}"
        );
        assert!(summary.ends_with("Converted 40 expenses to USD"), "{summary}");
        let receipts = receipt_service::list_pending_receipts(&state, user_id)
            .await
            .unwrap();
        assert_eq!(receipts.len(), 2);
    }

    #[tokio::test]
    async fn test_execute_upload_folder_csv_attaches_the_receipts_before_it() {
        let (state, user_id) = registered_state().await;
        usd_conversion::seed_usd_rate(&state, date("2026-09-15"), dec!(2.8230)).await;
        let folder = TempFolder::new();
        folder.copy_fixture("check3.html", "check3.html");
        folder.write("a_rows.csv", SOSEDI_CSV);
        let dir = folder.path();
        let (lines, summary) = upload_folder_ok(&state, user_id, dir).await;
        assert_eq!(
            lines,
            [
                format!("Importing 2 files from {dir}"),
                line("check3.html", "receipt 2026-09-15, 13.76 BYN, 6 items, pending"),
                line("a_rows.csv", "1 expense imported, 1 pending receipt attached"),
                String::new(),
            ]
        );
        assert!(
            summary.contains("2 files: 1 receipt imported, 1 expense imported"),
            "{summary}"
        );
        assert!(summary.ends_with("Converted 1 expenses to USD"), "{summary}");
        assert!(receipt_service::list_pending_receipts(&state, user_id)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn test_execute_upload_folder_skips_dot_files_and_subfolders() {
        let (state, user_id) = registered_state().await;
        let folder = TempFolder::new();
        folder.copy_fixture("check3.html", "check3.html");
        folder.copy_fixture(".hidden.html", "check4.html");
        folder.copy_fixture("sub/inner.html", "check4.html");
        let dir = folder.path();
        let (lines, summary) = upload_folder_ok(&state, user_id, dir).await;
        assert_eq!(
            lines,
            [
                format!("Importing 1 file from {dir} (1 subfolder skipped)"),
                line("check3.html", "receipt 2026-09-15, 13.76 BYN, 6 items, pending"),
                String::new(),
            ]
        );
        assert!(summary.contains("1 file: 1 receipt imported"), "{summary}");
        assert_eq!(
            receipt_service::list_pending_receipts(&state, user_id)
                .await
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn test_execute_upload_folder_twice_reports_duplicates() {
        let (state, user_id) = registered_state().await;
        usd_conversion::seed_usd_rates(&state, dec!(2.8230)).await;
        let folder = receipts_folder();
        let dir = folder.path();
        upload_folder_ok(&state, user_id, dir).await;
        let (lines, summary) = upload_folder_ok(&state, user_id, dir).await;
        assert_eq!(
            lines,
            [
                format!("Importing 4 files from {dir}"),
                line(
                    "check3.html",
                    "receipt already uploaded: 2026-09-15, 13.76 BYN (still pending)"
                ),
                line(
                    "check4.html",
                    "receipt already uploaded: 2026-08-28, 17.37 BYN (still pending)"
                ),
                line(
                    "notes.txt",
                    "not imported: expected at least 8 columns, got 1"
                ),
                line("monefy.csv", "0 expenses imported, 41 duplicates"),
                String::new(),
            ]
        );
        assert!(
            summary.contains("4 files: 3 duplicates, 1 file not imported"),
            "{summary}"
        );
    }

    #[tokio::test]
    async fn test_execute_upload_folder_empty_folder() {
        let (state, user_id) = registered_state().await;
        let folder = TempFolder::new();
        let dir = folder.path();
        let (lines, summary) = upload_folder_ok(&state, user_id, dir).await;
        assert!(lines.is_empty(), "{lines:?}");
        assert_eq!(summary, format!("No files to import in '{dir}'."));

        folder.mkdir("sub");
        let (_lines, summary) = upload_folder_ok(&state, user_id, dir).await;
        assert_eq!(
            summary,
            format!("No files to import in '{dir}' (1 subfolder skipped).")
        );
    }

    #[tokio::test]
    async fn test_execute_upload_folder_missing_path_prints_nothing() {
        let (state, user_id) = registered_state().await;
        let command = parse("upload /nonexistent/dir").unwrap();
        let err = execute(&state, user_id, &command, &mut |_| {
            panic!("a missing path prints no line")
        })
        .await
        .unwrap_err();
        assert!(
            err.to_string().contains("cannot read '/nonexistent/dir'"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn test_execute_upload_folder_lists_an_oversized_file() {
        let (state, user_id) = registered_state().await;
        let folder = TempFolder::new();
        std::fs::File::create(folder.0.join("big.bin"))
            .unwrap()
            .set_len(MAX_FILE_BYTES + 1)
            .unwrap();
        folder.copy_fixture("check3.html", "check3.html");
        let dir = folder.path();
        let (lines, summary) = upload_folder_ok(&state, user_id, dir).await;
        assert_eq!(
            lines,
            [
                format!("Importing 2 files from {dir}"),
                line("big.bin", "not imported: file is larger than 64 MiB"),
                line("check3.html", "receipt 2026-09-15, 13.76 BYN, 6 items, pending"),
                String::new(),
            ]
        );
        assert!(
            summary.contains("2 files: 1 receipt imported, 1 file not imported"),
            "{summary}"
        );
    }

    async fn import_folder_as(
        state: &AppState,
        user_id: Uuid,
        dir: &Path,
        shown: &str,
    ) -> (Vec<String>, AppResult<String>) {
        let lines = std::cell::RefCell::new(Vec::new());
        let result = import_folder(
            state,
            user_id,
            dir,
            shown,
            &mut |text| {
                lines.borrow_mut().push(text.to_string());
                Ok(())
            },
        )
        .await;
        (lines.into_inner(), result)
    }

    #[tokio::test]
    async fn test_import_folder_names_the_folder_as_typed() {
        let (state, user_id) = registered_state().await;
        let (lines, result) =
            import_folder_as(&state, user_id, Path::new("/nonexistent/dir"), "~/nope").await;
        assert!(lines.is_empty(), "{lines:?}");
        assert_eq!(
            result.unwrap_err().to_string(),
            "bad request: cannot read '~/nope': No such file or directory (os error 2)"
        );

        let folder = TempFolder::new();
        let (lines, summary) = import_folder_as(&state, user_id, &folder.0, "~/empty").await;
        assert!(lines.is_empty(), "{lines:?}");
        assert_eq!(summary.unwrap(), "No files to import in '~/empty'.");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_import_folder_lists_an_unreadable_file_by_the_typed_path() {
        use std::os::unix::fs::PermissionsExt;
        let (state, user_id) = registered_state().await;
        let folder = TempFolder::new();
        folder.write("a_secret.txt", "x");
        std::fs::set_permissions(
            folder.0.join("a_secret.txt"),
            std::fs::Permissions::from_mode(0o000),
        )
        .unwrap();
        folder.copy_fixture("b_check3.html", "check3.html");
        let (lines, summary) = import_folder_as(&state, user_id, &folder.0, "~/secret").await;
        let _ = std::fs::remove_dir_all(&folder.0);
        assert_eq!(
            lines,
            [
                "Importing 2 files from ~/secret".to_string(),
                line(
                    "a_secret.txt",
                    "not imported: cannot read '~/secret/a_secret.txt': Permission denied (os error 13)"
                ),
                line("b_check3.html", "receipt 2026-09-15, 13.76 BYN, 6 items, pending"),
                String::new(),
            ]
        );
        assert!(
            summary.unwrap().contains("2 files: 1 receipt imported, 1 file not imported"),
        );
    }

    #[tokio::test]
    async fn test_execute_upload_folder_stops_on_a_system_error() {
        let (state, user_id) = registered_state().await;
        let folder = TempFolder::new();
        folder.write("a_notes.txt", "not a receipt");
        folder.copy_fixture("b_check3.html", "check3.html");
        folder.copy_fixture("c_check4.html", "check4.html");
        let dir = folder.path();
        state.pool.close().await;
        let (lines, result) = upload_folder(&state, user_id, dir).await;
        assert_eq!(
            lines,
            [
                format!("Importing 3 files from {dir}"),
                line(
                    "a_notes.txt",
                    "not imported: expected at least 8 columns, got 1"
                ),
                "Stopped at 'b_check3.html' (file 2 of 3).".to_string(),
            ]
        );
        assert!(matches!(result, Err(AppError::Database(_))), "{result:?}");
    }

    #[tokio::test]
    async fn test_execute_upload_fixture() {
        let (state, user_id) = registered_state().await;
        usd_conversion::seed_usd_rates(&state, dec!(2.8230)).await;
        let cmd = parse("upload tests/fixtures/monefy.csv").unwrap();
        match execute(&state, user_id, &cmd, &mut |_| Ok(())).await.unwrap() {
            Outcome::Output(text) => {
                assert!(text.contains("Imported 41 expenses"));
                assert!(text.contains("Converted 40 expenses to USD"));
            }
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[tokio::test]
    async fn test_execute_upload_fixture_twice_reports_duplicates() {
        let (state, user_id) = registered_state().await;
        usd_conversion::seed_usd_rates(&state, dec!(2.8230)).await;
        let cmd = parse("upload tests/fixtures/monefy.csv").unwrap();
        execute(&state, user_id, &cmd, &mut |_| Ok(())).await.unwrap();
        match execute(&state, user_id, &cmd, &mut |_| Ok(())).await.unwrap() {
            Outcome::Output(text) => {
                assert!(text.contains("Imported 0 expenses"));
                assert!(text.contains("Skipped 41 duplicates (already imported)"));
            }
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[tokio::test]
    async fn test_execute_upload_receipt_fixture() {
        let (state, user_id) = registered_state().await;
        let cmd = parse("upload tests/fixtures/check.pdf").unwrap();
        match execute(&state, user_id, &cmd, &mut |_| Ok(())).await.unwrap() {
            Outcome::Output(text) => {
                assert!(text.contains(
                    "No matching expense for receipt 2026-11-02, 11.51 BYN — saved as pending, will attach when the CSV row is imported"
                ));
            }
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[tokio::test]
    async fn test_execute_upload_receipt_attaches_after_csv() {
        let (state, user_id) = registered_state().await;
        usd_conversion::seed_usd_rate(
            &state,
            NaiveDate::from_ymd_opt(2026, 11, 2).unwrap(),
            dec!(2.8230),
        )
        .await;
        let csv = "\
date,account,category,amount,currency,converted amount,currency,description
11/2/2026,Payment card,Food,-11.51,BYN,-11.51,BYN,Euroopt
";
        expense_service::import_csv(&state, user_id, csv)
            .await
            .unwrap();
        let cmd = parse("upload tests/fixtures/check.pdf").unwrap();
        match execute(&state, user_id, &cmd, &mut |_| Ok(())).await.unwrap() {
            Outcome::Output(text) => {
                assert!(text.contains(
                    "Receipt 2026-11-02, 11.51 BYN, 4 items attached to matching expense"
                ));
            }
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[tokio::test]
    async fn test_execute_upload_receipt_twice_reports_duplicate() {
        let (state, user_id) = registered_state().await;
        let cmd = parse("upload tests/fixtures/check.pdf").unwrap();
        execute(&state, user_id, &cmd, &mut |_| Ok(())).await.unwrap();
        match execute(&state, user_id, &cmd, &mut |_| Ok(())).await.unwrap() {
            Outcome::Output(text) => {
                assert!(
                    text.contains("Receipt already uploaded: 2026-11-02, 11.51 BYN (still pending)")
                );
            }
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[test]
    fn test_parse_receipts_command() {
        assert!(matches!(
            parse("receipts").unwrap(),
            Command::Receipts
        ));
    }

    #[test]
    fn test_parse_unconverted() {
        assert!(matches!(
            parse("unconverted").unwrap(),
            Command::Unconverted
        ));
    }

    #[tokio::test]
    async fn test_execute_unconverted_empty() {
        let (state, user_id) = registered_state().await;
        match execute(&state, user_id, &Command::Unconverted, &mut |_| Ok(())).await.unwrap() {
            Outcome::Output(text) => assert_eq!(text, "No unconverted expenses."),
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[tokio::test]
    async fn test_execute_unconverted_converted_rows_not_listed() {
        let (state, user_id) = registered_state().await;
        import_converted(&state, user_id, OVERVIEW_CSV).await;

        match execute(&state, user_id, &Command::Unconverted, &mut |_| Ok(())).await.unwrap() {
            Outcome::Output(text) => assert_eq!(text, "No unconverted expenses."),
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[tokio::test]
    async fn test_execute_unconverted_lists_rows() {
        let (state, user_id) = registered_state().await;
        import_unconverted(&state, user_id, MIXED_CSV).await;

        match execute(&state, user_id, &Command::Unconverted, &mut |_| Ok(())).await.unwrap() {
            Outcome::Output(text) => {
                assert!(text.contains("Date"));
                assert!(text.contains("Amount"));
                assert!(text.contains("2026-04-22"));
                assert!(text.contains("50.00 BYN"));
                assert!(text.contains("2026-05-01"));
                assert!(text.contains("25.00 EUR"));
                assert!(text.contains("Cash"));
            }
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[test]
    fn test_parse_upload_accepts_url() {
        let cmd = parse("upload https://example.com/receipt.html").unwrap();
        let Command::Upload { path } = cmd else {
            panic!("expected upload command");
        };
        assert_eq!(path, "https://example.com/receipt.html");
    }

    #[tokio::test]
    async fn test_execute_upload_html_fixture() {
        let (state, user_id) = registered_state().await;
        let cmd = parse("upload tests/fixtures/check3.html").unwrap();
        match execute(&state, user_id, &cmd, &mut |_| Ok(())).await.unwrap() {
            Outcome::Output(text) => {
                assert!(text.contains(
                    "No matching expense for receipt 2026-09-15, 13.76 BYN — saved as pending, will attach when the CSV row is imported"
                ));
            }
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[tokio::test]
    async fn test_execute_receipts_command_empty() {
        let (state, user_id) = registered_state().await;
        match execute(&state, user_id, &Command::Receipts, &mut |_| Ok(())).await.unwrap() {
            Outcome::Output(text) => assert_eq!(text, "No pending receipts."),
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[tokio::test]
    async fn test_execute_receipts_command_lists_pending() {
        let (state, user_id) = registered_state().await;
        let cmd = parse("upload tests/fixtures/check.pdf").unwrap();
        execute(&state, user_id, &cmd, &mut |_| Ok(())).await.unwrap();
        match execute(&state, user_id, &Command::Receipts, &mut |_| Ok(())).await.unwrap() {
            Outcome::Output(text) => {
                assert!(text.contains("2026-11-02"));
                assert!(text.contains("11.51"));
                assert!(text.contains("Payment card"));
            }
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[tokio::test]
    async fn test_execute_upload_missing_file() {
        let (state, user_id) = registered_state().await;
        let cmd = parse("upload /nonexistent/x.csv").unwrap();
        let err = execute(&state, user_id, &cmd, &mut |_| Ok(())).await.unwrap_err();
        assert!(err.to_string().contains("cannot read"));
    }

    #[tokio::test]
    async fn test_execute_upload_non_http_prefix_is_read_as_path() {
        let (state, user_id) = registered_state().await;
        let cmd = parse("upload file:///nonexistent/x.html").unwrap();
        let err = execute(&state, user_id, &cmd, &mut |_| Ok(())).await.unwrap_err();
        assert!(err.to_string().contains("cannot read"));
    }

    #[tokio::test]
    async fn test_execute_upload_lists_an_oversized_file() {
        let (state, user_id) = registered_state().await;
        let folder = TempFolder::new();
        std::fs::File::create(folder.0.join("big.bin"))
            .unwrap()
            .set_len(MAX_FILE_BYTES + 1)
            .unwrap();
        let cmd = parse(&format!("upload {}", folder.0.join("big.bin").display())).unwrap();
        let err = execute(&state, user_id, &cmd, &mut |_| Ok(())).await.unwrap_err();
        assert_eq!(err.to_string(), "bad request: file is larger than 64 MiB");
    }

    #[tokio::test]
    async fn test_execute_stats_empty() {
        let (state, user_id) = registered_state().await;
        let cmd = parse("stats").unwrap();
        match execute(&state, user_id, &cmd, &mut |_| Ok(())).await.unwrap() {
            Outcome::Output(text) => {
                assert_eq!(text, "No expenses for all dates.")
            }
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[tokio::test]
    async fn test_execute_stats_empty_names_the_period() {
        let (state, user_id) = registered_state().await;
        for (line, expected) in [
            ("stats last month", "No expenses 2026-08-01 - 2026-08-31."),
            ("stats 2026-09-15", "No expenses 2026-09-15."),
            ("stats from 2026-09-01", "No expenses from 2026-09-01."),
            ("stats summary to 2026-04-30", "No expenses until 2026-04-30."),
        ] {
            assert_eq!(run(&state, user_id, line).await, expected, "{line}");
        }
    }

    #[tokio::test]
    async fn test_execute_stats_overview() {
        let (state, user_id) = registered_state().await;
        expense_service::import_csv(&state, user_id, OVERVIEW_CSV)
            .await
            .unwrap();

        let cmd = parse("stats native").unwrap();
        match execute(&state, user_id, &cmd, &mut |_| Ok(())).await.unwrap() {
            Outcome::Output(text) => {
                assert!(text.contains("100.00 BYN"));
                assert!(text.contains("80.00 BYN"));
                assert!(text.contains("20.00 BYN"));
                assert!(text.contains("Food"));
                assert!(!text.contains("amounts in USD"));
                assert!(!text.contains("Mixed currencies"));
            }
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[tokio::test]
    async fn test_execute_stats_date_filter() {
        let (state, user_id) = registered_state().await;
        expense_service::import_csv(&state, user_id, OVERVIEW_CSV)
            .await
            .unwrap();

        let cmd = parse("stats native from 2026-05-01 to 2026-05-31").unwrap();
        match execute(&state, user_id, &cmd, &mut |_| Ok(())).await.unwrap() {
            Outcome::Output(text) => {
                assert!(text.contains("30.00 BYN"));
                assert!(!text.contains("50.00"));
            }
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[tokio::test]
    async fn test_execute_stats_usd_sums_and_caption() {
        let (state, user_id) = registered_state().await;
        import_converted(&state, user_id, OVERVIEW_CSV).await;

        let cmd = parse("stats").unwrap();
        match execute(&state, user_id, &cmd, &mut |_| Ok(())).await.unwrap() {
            Outcome::Output(text) => {
                assert!(text.starts_with("Expenses for all dates\n\nTotal income"));
                assert!(text.contains("40.00 USD"));
                assert!(text.contains("32.00 USD"));
                assert!(text.contains("8.00 USD"));
                assert!(text.contains("Food"));
                assert!(!text.contains("excluded"));
            }
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[tokio::test]
    async fn test_execute_stats_native_sums_after_conversion() {
        let (state, user_id) = registered_state().await;
        import_converted(&state, user_id, OVERVIEW_CSV).await;

        let cmd = parse("stats native").unwrap();
        match execute(&state, user_id, &cmd, &mut |_| Ok(())).await.unwrap() {
            Outcome::Output(text) => {
                assert!(text.contains("100.00 BYN"));
                assert!(text.contains("80.00 BYN"));
                assert!(text.contains("20.00 BYN"));
                assert!(!text.contains("amounts in USD"));
                assert!(!text.contains("Mixed currencies"));
                assert!(!text.contains("40.00"));
            }
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[tokio::test]
    async fn test_execute_stats_usd_excluded_caption_with_eur_row() {
        let (state, user_id) = registered_state().await;
        import_converted(&state, user_id, MIXED_CSV).await;

        let cmd = parse("stats").unwrap();
        match execute(&state, user_id, &cmd, &mut |_| Ok(())).await.unwrap() {
            Outcome::Output(text) => {
                assert!(text.starts_with(
                    "Expenses for all dates\n(1 expense excluded, no USD amount)\n\n"
                ));
                assert!(text.contains("20.00 USD"));
                assert!(!text.contains("25.00"));
            }
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[tokio::test]
    async fn test_execute_stats_does_not_convert() {
        let (state, user_id) = registered_state().await;
        import_unconverted(&state, user_id, OVERVIEW_CSV).await;

        let cmd = parse("stats").unwrap();
        match execute(&state, user_id, &cmd, &mut |_| Ok(())).await.unwrap() {
            Outcome::Output(text) => {
                assert!(text.starts_with(
                    "Expenses for all dates\n(3 expenses excluded, no USD amount)\n\n"
                ));
                assert!(text.contains("0.00 USD"));
                assert!(text.contains("Category"));
                assert!(!text.contains("Food"));
                assert!(!text.contains("80.00"));
            }
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[tokio::test]
    async fn test_execute_stats_native_mixed_currency_falls_back_to_usd() {
        let (state, user_id) = registered_state().await;
        import_converted(&state, user_id, MIXED_CSV).await;

        let cmd = parse("stats native").unwrap();
        match execute(&state, user_id, &cmd, &mut |_| Ok(())).await.unwrap() {
            Outcome::Output(text) => {
                assert!(text.starts_with(
                    "Expenses for all dates\nMixed currencies (BYN, EUR): showing USD conversion (1 expense excluded, no USD amount)\n\n"
                ));
                assert!(text.contains("20.00 USD"));
                assert!(!text.contains("not comparable"));
                assert!(!text.contains("75.00"));
            }
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[tokio::test]
    async fn test_execute_stats_timeline_defaults_to_month() {
        let (state, user_id) = registered_state().await;
        import_converted(&state, user_id, OVERVIEW_CSV).await;

        let cmd = parse("stats timeline").unwrap();
        match execute(&state, user_id, &cmd, &mut |_| Ok(())).await.unwrap() {
            Outcome::Output(text) => {
                assert!(text.starts_with("Expenses for all dates\n\nPeriod"));
                assert!(text.contains("2026-04"));
                assert!(text.contains("2026-05"));
                assert!(!text.contains("2026-04-22"));
                assert!(text.contains("20.00 USD"));
                assert!(text.contains("12.00 USD"));
            }
            Outcome::Exit => panic!("expected output"),
        }
    }

    const SOSEDI_CSV: &str = "\
date,account,category,amount,currency,converted amount,currency,description
09/15/2026,Payment card,Food,-13.76,BYN,-13.76,BYN,Sosedi
";

    const WEEK_CSV: &str = "\
date,account,category,amount,currency,converted amount,currency,description
09/13/2026,Cash,Food,-10,BYN,-10,BYN,
09/15/2026,Cash,Food,-30,BYN,-30,BYN,
";

    async fn run(state: &AppState, user_id: Uuid, line: &str) -> String {
        let cmd = parse(line).unwrap();
        match execute(state, user_id, &cmd, &mut |_| Ok(())).await.unwrap() {
            Outcome::Output(text) => text,
            Outcome::Exit => panic!("expected output"),
        }
    }

    async fn upload(state: &AppState, user_id: Uuid, path: &str) {
        run(state, user_id, &format!("upload {path}")).await;
    }

    async fn upload_html_receipts(state: &AppState, user_id: Uuid) {
        upload(state, user_id, "tests/fixtures/check3.html").await;
        upload(state, user_id, "tests/fixtures/check4.html").await;
    }

    #[tokio::test]
    async fn test_execute_items_empty() {
        let (state, user_id) = registered_state().await;
        for line in ["items", "items top 3", "items find молоко"] {
            assert_eq!(run(&state, user_id, line).await, "No receipts for all dates.");
        }
    }

    #[tokio::test]
    async fn test_execute_items_journal() {
        let (state, user_id) = registered_state().await;
        upload_html_receipts(&state, user_id).await;
        let text = run(&state, user_id, "items").await;
        assert!(text.starts_with("Receipts for all dates\n\n2026-08-28  1 receipt  17.37 BYN\n"), "{text}");
        assert!(text.contains("     17.37 BYN  Payment card  pending\n        2.94 BYN x 1          2.94 BYN  ПЕЧЕНЬЕ ОВС.УМНЫЙ ВЫБОР ВИКТОРИЯ 300Г"), "{text}");
        assert!(text.contains("        3.94 BYN x 1          3.49 BYN  ПЕЧЕНЬЕ СПАРТАК ВЕСЕННЯЯ РАПСОДИЯ 300Г"), "{text}");
        assert!(text.contains("       16.99 BYN x 0.644     10.94 BYN  П/Ф ЦЫПЛ.БРОЙЛ.ФИЛЕ ПО-ОСОБЕННОМУ 1КГ"), "{text}");
        assert!(text.contains("\n\n2026-09-15  1 receipt  13.76 BYN\n"), "{text}");
        assert!(text.ends_with("2 receipts, 9 items, 31.13 BYN (2 pending, 31.13 BYN)"), "{text}");
    }

    #[tokio::test]
    async fn test_execute_items_journal_attached_shows_expense() {
        let (state, user_id) = registered_state().await;
        expense_service::import_csv(&state, user_id, SOSEDI_CSV)
            .await
            .unwrap();
        upload(&state, user_id, "tests/fixtures/check3.html").await;
        let text = run(&state, user_id, "items").await;
        assert!(text.contains("     13.76 BYN  Payment card  Sosedi  Food\n"), "{text}");
        assert!(text.ends_with("1 receipt, 6 items, 13.76 BYN"), "{text}");
        assert!(!text.contains("pending"), "{text}");
    }

    #[tokio::test]
    async fn test_execute_items_journal_keeps_category_for_expense_moved_out_of_range() {
        let (state, user_id) = registered_state().await;
        expense_service::import_csv(&state, user_id, SOSEDI_CSV)
            .await
            .unwrap();
        upload(&state, user_id, "tests/fixtures/check3.html").await;
        let expense = expense_service::get_user_expenses(&state, user_id, None, None, None)
            .await
            .unwrap()
            .remove(0);
        expense_service::update_expense(&state, user_id, expense.id, UpdateExpenseRequest {
            date: date("2026-10-15"),
            account: expense.account,
            category: expense.category,
            amount: expense.amount,
            kind: expense.kind,
            currency: expense.currency,
            description: expense.description,
        })
        .await
        .unwrap();
        let text = run(&state, user_id, "items 2026-09-15").await;
        assert!(text.contains("Sosedi  Food"), "{text}");
    }

    #[tokio::test]
    async fn test_execute_items_period_words() {
        let (state, user_id) = registered_state().await;
        upload_html_receipts(&state, user_id).await;
        let text = run(&state, user_id, "items week").await;
        assert!(text.starts_with("Receipts 2026-09-14 - 2026-09-20"), "{text}");
        assert!(text.ends_with("1 receipt, 6 items, 13.76 BYN (1 pending, 13.76 BYN)"), "{text}");
        let text = run(&state, user_id, "items last month").await;
        assert!(text.starts_with("Receipts 2026-08-01 - 2026-08-31"), "{text}");
        assert!(text.ends_with("1 receipt, 3 items, 17.37 BYN (1 pending, 17.37 BYN)"), "{text}");
        assert_eq!(run(&state, user_id, "items last day").await, "No receipts 2026-09-14.");
    }

    #[tokio::test]
    async fn test_execute_items_top() {
        let (state, user_id) = registered_state().await;
        upload_html_receipts(&state, user_id).await;
        let text = run(&state, user_id, "items top 3").await;
        assert!(text.starts_with("Top products for all dates\n\n"), "{text}");
        assert!(text.contains("\n0.644       1     10.94 BYN   35.1%  П/Ф ЦЫПЛ.БРОЙЛ.ФИЛЕ ПО-ОСОБЕННОМУ 1КГ"), "{text}");
        assert!(text.ends_with("Top 3 of 8 products, 19.42 of 31.13 BYN"), "{text}");
        assert!(run(&state, user_id, "items top").await.ends_with("8 products, 31.13 BYN"));
        let text = run(&state, user_id, "items top 5 find МОЛОКО").await;
        assert!(text.starts_with("Top products matching \"МОЛОКО\" for all dates"), "{text}");
        assert!(text.ends_with("3 products, 7.38 BYN"), "{text}");
        let text = run(&state, user_id, "items 2026-08-28 top").await;
        assert!(text.starts_with("Top products 2026-08-28\n\n"), "{text}");
        assert!(text.ends_with("3 products, 17.37 BYN"), "{text}");
    }

    #[tokio::test]
    async fn test_execute_items_find() {
        let (state, user_id) = registered_state().await;
        upload_html_receipts(&state, user_id).await;
        let text = run(&state, user_id, "items find   молоко  ").await;
        assert!(text.starts_with("Items matching \"молоко\" for all dates\n\n"), "{text}");
        assert!(text.contains("2026-09-15      0.82 BYN x 1          0.82 BYN  МОЛОКО ДЕТ.ДЕПИ 3.2% 250МЛ"), "{text}");
        assert!(text.ends_with("4 lines, 7.38 BYN"), "{text}");
        assert_eq!(run(&state, user_id, "items find zzz").await, "No items matching \"zzz\".");
        assert_eq!(run(&state, user_id, "items top 5 find zzz").await, "No items matching \"zzz\".");
    }

    #[tokio::test]
    async fn test_execute_stats_period_word() {
        let (state, user_id) = registered_state().await;
        expense_service::import_csv(&state, user_id, WEEK_CSV)
            .await
            .unwrap();
        let text = run(&state, user_id, "stats native week").await;
        assert!(text.contains("30.00 BYN"), "{text}");
        assert!(!text.contains("10.00 BYN"), "{text}");
        let text = run(&state, user_id, "stats native last week").await;
        assert!(text.starts_with("Expenses 2026-09-07 - 2026-09-13\n\n"), "{text}");
        assert!(text.contains("10.00 BYN"), "{text}");
        assert!(!text.contains("30.00 BYN"), "{text}");
    }

    #[tokio::test]
    async fn test_execute_stats_header_names_the_period() {
        let (state, user_id) = registered_state().await;
        expense_service::import_csv(&state, user_id, OVERVIEW_CSV)
            .await
            .unwrap();

        for (line, header) in [
            ("stats native year", "Expenses 2026-01-01 - 2026-12-31\n\n"),
            ("stats native 2026-04-22", "Expenses 2026-04-22\n\n"),
            ("stats native from 2026-05-01", "Expenses from 2026-05-01\n\n"),
            (
                "stats account native to 2026-04-30",
                "Expenses until 2026-04-30\n\n",
            ),
            (
                "stats timeline day native year",
                "Expenses 2026-01-01 - 2026-12-31\n\n",
            ),
        ] {
            let text = run(&state, user_id, line).await;
            assert!(text.starts_with(header), "{line}: {text}");
        }
    }

    #[tokio::test]
    async fn test_execute_help_and_exit() {
        let (state, user_id) = registered_state().await;
        match execute(&state, user_id, &Command::Help, &mut |_| Ok(())).await.unwrap() {
            Outcome::Output(text) => assert!(text.contains("upload")),
            Outcome::Exit => panic!("expected output"),
        }
        assert!(matches!(
            execute(&state, user_id, &Command::Exit, &mut |_| Ok(())).await.unwrap(),
            Outcome::Exit
        ));
    }
}
