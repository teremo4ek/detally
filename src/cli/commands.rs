use std::iter::Peekable;
use std::str::SplitWhitespace;

use chrono::NaiveDate;
use uuid::Uuid;

use crate::common::error::{AppError, AppResult};
use crate::common::models::ReceiptStatus;
use crate::common::services::analytics_service::{AmountKind, GroupBy};
use crate::common::services::expense_service::{self, UploadOutcome};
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
                return Err(AppError::BadRequest("usage: upload <path|url>".into()));
            }
            Ok(Command::Upload {
                path: rest.to_string(),
            })
        }
        "stats" => parse_stats(rest, today),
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

pub async fn execute(state: &AppState, user_id: Uuid, command: &Command) -> AppResult<Outcome> {
    match command {
        Command::Upload { path } => {
            // documented routing: only http(s) prefixes are urls, anything else
            // (file:// included) is a local path
            let is_url = path.starts_with("http://") || path.starts_with("https://");
            let (outcome, conversion) = if is_url {
                expense_service::import_url(state, user_id, path).await?
            } else {
                let data = std::fs::read(path)
                    .map_err(|e| AppError::BadRequest(format!("cannot read '{path}': {e}")))?;
                expense_service::import_bytes(state, user_id, &data).await?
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
                return Ok(Outcome::Output(
                    "No expenses found for the selected period.".into(),
                ));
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
            let output = match views::stats_caption(&expenses, kind, mixed_native) {
                Some(caption) => format!("{caption}\n\n{rendered}"),
                None => rendered,
            };
            Ok(Outcome::Output(output))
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
        assert!(parse("upload").is_err());
        assert!(parse("upload   ").is_err());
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

    #[tokio::test]
    async fn test_execute_upload_fixture() {
        let (state, user_id) = registered_state().await;
        usd_conversion::seed_usd_rates(&state, dec!(2.8230)).await;
        let cmd = parse("upload tests/fixtures/monefy.csv").unwrap();
        match execute(&state, user_id, &cmd).await.unwrap() {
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
        execute(&state, user_id, &cmd).await.unwrap();
        match execute(&state, user_id, &cmd).await.unwrap() {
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
        match execute(&state, user_id, &cmd).await.unwrap() {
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
        match execute(&state, user_id, &cmd).await.unwrap() {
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
        execute(&state, user_id, &cmd).await.unwrap();
        match execute(&state, user_id, &cmd).await.unwrap() {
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
        match execute(&state, user_id, &Command::Unconverted).await.unwrap() {
            Outcome::Output(text) => assert_eq!(text, "No unconverted expenses."),
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[tokio::test]
    async fn test_execute_unconverted_converted_rows_not_listed() {
        let (state, user_id) = registered_state().await;
        import_converted(&state, user_id, OVERVIEW_CSV).await;

        match execute(&state, user_id, &Command::Unconverted).await.unwrap() {
            Outcome::Output(text) => assert_eq!(text, "No unconverted expenses."),
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[tokio::test]
    async fn test_execute_unconverted_lists_rows() {
        let (state, user_id) = registered_state().await;
        import_unconverted(&state, user_id, MIXED_CSV).await;

        match execute(&state, user_id, &Command::Unconverted).await.unwrap() {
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
        match execute(&state, user_id, &cmd).await.unwrap() {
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
        match execute(&state, user_id, &Command::Receipts).await.unwrap() {
            Outcome::Output(text) => assert_eq!(text, "No pending receipts."),
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[tokio::test]
    async fn test_execute_receipts_command_lists_pending() {
        let (state, user_id) = registered_state().await;
        let cmd = parse("upload tests/fixtures/check.pdf").unwrap();
        execute(&state, user_id, &cmd).await.unwrap();
        match execute(&state, user_id, &Command::Receipts).await.unwrap() {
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
        let err = execute(&state, user_id, &cmd).await.unwrap_err();
        assert!(err.to_string().contains("cannot read"));
    }

    #[tokio::test]
    async fn test_execute_upload_non_http_prefix_is_read_as_path() {
        let (state, user_id) = registered_state().await;
        let cmd = parse("upload file:///nonexistent/x.html").unwrap();
        let err = execute(&state, user_id, &cmd).await.unwrap_err();
        assert!(err.to_string().contains("cannot read"));
    }

    #[tokio::test]
    async fn test_execute_stats_empty() {
        let (state, user_id) = registered_state().await;
        let cmd = parse("stats").unwrap();
        match execute(&state, user_id, &cmd).await.unwrap() {
            Outcome::Output(text) => {
                assert_eq!(text, "No expenses found for the selected period.")
            }
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[tokio::test]
    async fn test_execute_stats_overview() {
        let (state, user_id) = registered_state().await;
        expense_service::import_csv(&state, user_id, OVERVIEW_CSV)
            .await
            .unwrap();

        let cmd = parse("stats native").unwrap();
        match execute(&state, user_id, &cmd).await.unwrap() {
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
        match execute(&state, user_id, &cmd).await.unwrap() {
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
        match execute(&state, user_id, &cmd).await.unwrap() {
            Outcome::Output(text) => {
                assert!(text.starts_with("Total income"));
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
        match execute(&state, user_id, &cmd).await.unwrap() {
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
        match execute(&state, user_id, &cmd).await.unwrap() {
            Outcome::Output(text) => {
                assert!(text.starts_with("(1 expense excluded, no USD amount)\n\n"));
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
        match execute(&state, user_id, &cmd).await.unwrap() {
            Outcome::Output(text) => {
                assert!(text.starts_with(
                    "(3 expenses excluded, no USD amount)\n\n"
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
        match execute(&state, user_id, &cmd).await.unwrap() {
            Outcome::Output(text) => {
                assert!(text.starts_with(
                    "Mixed currencies (BYN, EUR): showing USD conversion (1 expense excluded, no USD amount)\n\n"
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
        match execute(&state, user_id, &cmd).await.unwrap() {
            Outcome::Output(text) => {
                assert!(text.starts_with("Period"));
                assert!(text.contains("2026-04"));
                assert!(text.contains("2026-05"));
                assert!(!text.contains("2026-04-22"));
                assert!(text.contains("20.00 USD"));
                assert!(text.contains("12.00 USD"));
            }
            Outcome::Exit => panic!("expected output"),
        }
    }

    #[tokio::test]
    async fn test_execute_help_and_exit() {
        let (state, user_id) = registered_state().await;
        match execute(&state, user_id, &Command::Help).await.unwrap() {
            Outcome::Output(text) => assert!(text.contains("upload")),
            Outcome::Exit => panic!("expected output"),
        }
        assert!(matches!(
            execute(&state, user_id, &Command::Exit).await.unwrap(),
            Outcome::Exit
        ));
    }
}
