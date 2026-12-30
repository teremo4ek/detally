use std::collections::{BTreeSet, HashMap};

use chrono::NaiveDate;
use rust_decimal::Decimal;
use rust_decimal::dec;
use rust_decimal::prelude::ToPrimitive;
use uuid::Uuid;

use crate::common::models::{
    AccountBreakdown, CategoryBreakdown, Expense, Receipt, SummaryResponse, TimelinePoint,
};
use crate::common::services::analytics_service::{
    AmountKind, FoundItems, ItemJournal, TopProducts,
};
use crate::common::error::AppError;
use crate::common::models::ReceiptStatus;
use crate::common::services::expense_service::UploadOutcome;
use crate::common::services::receipt_service::CURRENCY;

use super::style;

pub fn render_help() -> String {
    let commands = [
        (
            "upload <path|url|folder>",
            "import a Monefy CSV or a receipt (PDF, HTML, photo, URL), or a folder",
        ),
        ("stats [VIEW] [PERIOD]", "overview: totals and spending by category"),
        ("items [PERIOD]", "receipt items by day and receipt (BYN)"),
        ("items top [N]", "top products by amount spent (default 10)"),
        (
            "items find <text>",
            "receipt lines whose name contains the text (the rest of the line)",
        ),
        (
            "receipts",
            "pending receipts, waiting for a matching expense",
        ),
        ("unconverted", "expenses still missing a USD amount"),
        ("help", "show this help"),
        ("exit", "quit"),
    ];
    let words = [
        "VIEW     summary, category, account, timeline [day|week|month|year]",
        "PERIOD   day, week, month, year, with 'last' in front for the previous one ('last month'),",
        "         or one date, or 'from <date> to <date>'",
        "native   stats shows USD by default; 'native' gives the original currencies, USD when mixed.",
        "Dates are YYYY-MM-DD. A period cannot be combined with 'from' or 'to'.",
    ];
    let examples = [
        [
            "stats last month",
            "stats account native",
            "stats timeline week",
        ],
        ["items top 5", "items find молоко", "upload ~/receipts"],
    ];

    let mut lines = vec![style::bold("Commands:")];
    for (name, desc) in commands {
        let padded = format!("{name:<25}");
        let verb = name.split(' ').next().unwrap_or(name);
        let (verb, rest) = padded.split_at(verb.len());
        lines.push(format!("  {}{rest}  {desc}", style::bold(verb)));
    }
    lines.push(String::new());
    lines.extend(words.map(String::from));
    lines.push(String::new());
    lines.push(style::bold("Examples:"));
    for row in examples {
        lines.push(format!("  {:<21}{:<25}{}", row[0], row[1], row[2]));
    }
    lines.join("\n")
}

pub fn stats_caption(
    expenses: &[Expense],
    kind: AmountKind,
    mixed_native: bool,
) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if mixed_native {
        let currencies: BTreeSet<&str> = expenses.iter().map(|e| e.currency.as_str()).collect();
        let list = currencies.into_iter().collect::<Vec<_>>().join(", ");
        parts.push(format!("Mixed currencies ({list}): showing USD conversion"));
    }
    if kind == AmountKind::Usd {
        let excluded = expenses.iter().filter(|e| e.amount_usd.is_none()).count();
        if excluded > 0 {
            let noun = if excluded == 1 { "expense" } else { "expenses" };
            parts.push(format!("({excluded} {noun} excluded, no USD amount)"));
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

pub fn render_summary(s: &SummaryResponse, currency: &str) -> String {
    let lines = [
        format!(
            "{}{}",
            format_args!("{:<14}", "Total income"),
            style::green(&format!("{:>12.2} {currency}", s.total_income))
        ),
        format!(
            "{}{}",
            format_args!("{:<14}", "Total expense"),
            style::red(&format!("{:>12.2} {currency}", s.total_expense))
        ),
        format!(
            "{}{}",
            format_args!("{:<14}", "Net"),
            style::bold(&format!("{:>12.2} {currency}", s.net))
        ),
    ];
    lines.join("\n")
}

pub fn render_categories(rows: &[CategoryBreakdown], currency: &str) -> String {
    let mut lines = vec![style::bold(&format!(
        "{:<18}{:>14}{:>9}",
        "Category", "Amount", "Share"
    ))];
    for row in rows {
        lines.push(with_bar(
            format!(
                "{:<18}{:>10.2} {}{:>8.2}%",
                row.category, row.amount, currency, row.percentage
            ),
            row.percentage,
        ));
    }
    lines.join("\n")
}

pub fn render_accounts(rows: &[AccountBreakdown], currency: &str) -> String {
    let mut lines = vec![style::bold(&format!(
        "{:<14}{:>14}{:>14}",
        "Account", "Income", "Expense"
    ))];
    for row in rows {
        lines.push(format!(
            "{:<14}{:>10.2} {}{:>10.2} {}",
            row.account, row.income, currency, row.expense, currency
        ));
    }
    lines.join("\n")
}

pub fn render_timeline(rows: &[TimelinePoint], currency: &str) -> String {
    let mut lines = vec![style::bold(&format!(
        "{:<25}{:>14}{:>14}",
        "Period", "Income", "Expense"
    ))];
    let largest = rows
        .iter()
        .map(|row| row.expense)
        .max()
        .unwrap_or(Decimal::ZERO);
    for row in rows {
        let share = if largest > Decimal::ZERO {
            row.expense / largest * dec!(100)
        } else {
            Decimal::ZERO
        };
        lines.push(with_bar(
            format!(
                "{:<25}{:>10.2} {}{:>10.2} {}",
                row.period, row.income, currency, row.expense, currency
            ),
            share,
        ));
    }
    lines.join("\n")
}

pub fn render_unconverted(expenses: &[Expense]) -> String {
    let mut lines = vec![style::bold(&format!(
        "{:<12}{:<14}{:<18}{:>14}  {}",
        "Date", "Account", "Category", "Amount", "Description"
    ))];
    for e in expenses {
        // NaiveDate and Account Display impls ignore format width (no f.pad);
        // pre-formatting to String lets the built-in str Display apply padding
        lines.push(format!(
            "{:<12}{:<14}{:<18}{:>10.2} {}  {}",
            e.date.to_string(),
            e.account.to_string(),
            e.category,
            e.amount,
            e.currency,
            e.description
        ));
    }
    lines.join("\n")
}

pub fn render_pending_receipts(receipts: &[Receipt]) -> String {    let mut lines = vec![style::bold(&format!(
        "{:<12}{:>8}  {:>5}  {}",
        "Date", "Total", "Items", "Account"
    ))];
    for receipt in receipts {
        lines.push(format!(
            "{:<12}{:>8}  {:>5}  {}",
            receipt.date, receipt.total, receipt.items.len(), receipt.account
        ));
    }
    lines.join("\n")
}

pub(crate) fn range_label(from: Option<NaiveDate>, to: Option<NaiveDate>) -> String {
    match (from, to) {
        (Some(from), Some(to)) if from == to => from.to_string(),
        (Some(from), Some(to)) => format!("{from} - {to}"),
        (Some(from), None) => format!("from {from}"),
        (None, Some(to)) => format!("until {to}"),
        (None, None) => String::from("for all dates"),
    }
}

fn money(amount: Decimal) -> String {
    format!("{:.2}", amount.round_dp(2))
}

fn count(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("{n} {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

const BAR_CELLS: Decimal = dec!(20);

fn bar(share: Decimal) -> String {
    if share <= Decimal::ZERO {
        return String::new();
    }
    let cells = (share / dec!(100) * BAR_CELLS)
        .round()
        .clamp(Decimal::ONE, BAR_CELLS);
    "█".repeat(cells.to_usize().unwrap_or_default())
}

fn with_bar(text: String, share: Decimal) -> String {
    let bar = bar(share);
    if bar.is_empty() {
        text
    } else {
        format!("{text}  {bar}")
    }
}

fn receipt_line(receipt: &Receipt, expenses: &HashMap<Uuid, &Expense>) -> String {
    let expense = receipt.expense_id.and_then(|id| expenses.get(&id));
    let details = match expense {
        Some(expense) if expense.description.is_empty() => expense.category.clone(),
        Some(expense) => format!("{}  {}", expense.description, expense.category),
        None if receipt.expense_id.is_none() => style::dim("pending"),
        None => String::new(),
    };
    format!(
        "  {:>8} {}  {:<12}  {details}",
        money(receipt.total),
        CURRENCY,
        receipt.account.to_string(),
    )
    .trim_end()
    .to_string()
}

pub fn render_item_journal(
    journal: &ItemJournal<'_>,
    expenses: &HashMap<Uuid, &Expense>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
) -> String {
    let mut lines = vec![format!("Receipts {}", range_label(from, to))];
    for day in &journal.days {
        lines.push(String::new());
        lines.push(style::bold(&format!(
            "{}  {}  {} {CURRENCY}",
            day.date,
            count(day.receipts.len(), "receipt"),
            money(day.total)
        )));
        for receipt in &day.receipts {
            lines.push(receipt_line(receipt, expenses));
            for item in &receipt.items {
                lines.push(format!(
                    "    {:>8} {CURRENCY} x {:<6} {:>8} {CURRENCY}  {}",
                    item.unit_price,
                    item.quantity.normalize(),
                    money(item.total),
                    item.name
                ));
            }
        }
    }

    let mut totals = format!(
        "{}, {}, {} {CURRENCY}",
        count(journal.receipts, "receipt"),
        count(journal.items, "item"),
        money(journal.total)
    );
    if journal.pending > 0 {
        totals.push_str(&format!(
            " ({} pending, {} {CURRENCY})",
            journal.pending,
            money(journal.pending_total)
        ));
    }
    lines.push(String::new());
    lines.push(style::bold(&totals));
    lines.join("\n")
}

pub fn render_top_products(
    top: &TopProducts,
    needle: Option<&str>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
) -> String {
    let subject = match needle {
        Some(needle) => format!("products matching \"{needle}\""),
        None => String::from("products"),
    };
    let mut lines = vec![
        format!("Top {subject} {}", range_label(from, to)),
        String::new(),
        style::bold(&format!(
            "  Qty  Bought    Amount {CURRENCY}  Share   Product"
        )),
    ];
    for product in &top.products {
        lines.push(format!(
            "{:>5}  {:>6}  {:>8} {CURRENCY}  {:>5.1}%  {}",
            product.quantity.normalize(),
            product.purchases,
            money(product.amount),
            product.share,
            product.name
        ));
    }

    let footer = if top.products.len() == top.total_products {
        format!(
            "{}, {} {CURRENCY}",
            count(top.products.len(), "product"),
            money(top.shown_amount)
        )
    } else {
        format!(
            "Top {} of {} products, {} of {} {CURRENCY}",
            top.products.len(),
            top.total_products,
            money(top.shown_amount),
            money(top.total_amount)
        )
    };
    lines.push(String::new());
    lines.push(footer);
    lines.join("\n")
}

pub fn render_found_items(
    found: &FoundItems<'_>,
    needle: &str,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
) -> String {
    let mut lines = vec![
        format!("Items matching \"{needle}\" {}", range_label(from, to)),
        String::new(),
    ];
    for line in &found.lines {
        lines.push(format!(
            "{}  {:>8} {CURRENCY} x {:<6} {:>8} {CURRENCY}  {}",
            line.receipt.date,
            line.item.unit_price,
            line.item.quantity.normalize(),
            money(line.item.total),
            line.item.name
        ));
    }
    lines.push(String::new());
    lines.push(format!(
        "{}, {} {CURRENCY}",
        count(found.lines.len(), "line"),
        money(found.total)
    ));
    lines.join("\n")
}

const FOLDER_NAME_COLUMN: usize = 24;

#[derive(Default)]
pub struct FolderReport {
    pub files: usize,
    pub receipts: usize,
    pub expenses: usize,
    pub duplicates: usize,
    pub not_imported: usize,
    pub converted: usize,
    pub skipped: usize,
}

pub fn render_folder_header(path: &str, files: usize, subfolders: usize) -> String {
    let skipped = if subfolders > 0 {
        format!(" ({} skipped)", count(subfolders, "subfolder"))
    } else {
        String::new()
    };
    if files == 0 {
        return format!("No files to import in '{path}'{skipped}.");
    }
    format!(
        "Importing {} from {path}{skipped}",
        count(files, "file")
    )
}

fn folder_line(name: &str, text: String) -> String {
    format!("{name:<width$}  {text}", width = FOLDER_NAME_COLUMN)
}

pub fn folder_file_line(name: &str, outcome: &UploadOutcome) -> String {
    let text = match outcome {
        UploadOutcome::Receipt(receipt) => match receipt.status {
            ReceiptStatus::Attached => format!(
                "receipt {}, {} {}, {}, attached to matching expense",
                receipt.date,
                receipt.total,
                receipt.currency,
                count(receipt.item_count, "item")
            ),
            ReceiptStatus::Pending => format!(
                "receipt {}, {} {}, {}, pending",
                receipt.date,
                receipt.total,
                receipt.currency,
                count(receipt.item_count, "item")
            ),
            ReceiptStatus::Duplicate => {
                let state = if receipt.expense_id.is_some() {
                    "attached to an expense"
                } else {
                    "still pending"
                };
                format!(
                    "receipt already uploaded: {}, {} {} ({state})",
                    receipt.date, receipt.total, receipt.currency
                )
            }
        },
        UploadOutcome::Csv(report) => {
            let mut text = format!("{} imported", count(report.imported, "expense"));
            if report.duplicates > 0 {
                text.push_str(&format!(
                    ", {}",
                    count(report.duplicates, "duplicate")
                ));
            }
            if report.receipts_attached > 0 {
                text.push_str(&format!(
                    ", {} attached",
                    count(report.receipts_attached, "pending receipt")
                ));
            }
            text
        }
    };
    folder_line(name, text)
}

pub fn error_text(e: &AppError) -> String {
    match e {
        AppError::BadRequest(message)
        | AppError::Validation(message)
        | AppError::Conflict(message) => message.clone(),
        AppError::Unauthorized => "wrong email or password".into(),
        other => other.to_string(),
    }
}

pub fn folder_failure_line(name: &str, error: &AppError) -> String {
    folder_line(name, format!("not imported: {}", error_text(error)))
}

pub fn folder_stop_line(name: &str, file: usize, total: usize) -> String {
    format!("Stopped at '{name}' (file {file} of {total}).")
}

pub fn render_folder_summary(report: &FolderReport) -> String {
    let mut parts = Vec::new();
    for (n, noun, rest) in [
        (report.receipts, "receipt", " imported"),
        (report.expenses, "expense", " imported"),
        (report.duplicates, "duplicate", ""),
        (report.not_imported, "file", " not imported"),
    ] {
        if n > 0 {
            parts.push(format!("{}{rest}", count(n, noun)));
        }
    }
    if parts.is_empty() {
        parts.push("nothing imported".to_string());
    }
    let mut lines = vec![style::bold(&format!(
        "{}: {}",
        count(report.files, "file"),
        parts.join(", ")
    ))];
    if report.converted + report.skipped > 0 {
        let mut conversion = format!("Converted {} expenses to USD", report.converted);
        if report.skipped > 0 {
            conversion.push_str(&format!(
                ", {} left unconverted (will retry on next upload)",
                report.skipped
            ));
        }
        lines.push(conversion);
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::models::{Account, ReceiptReport, TransactionKind};
    use crate::common::services::expense_service::ImportReport;
    use crate::common::services::analytics_service as analytics;
    use chrono::NaiveDate;
    use rust_decimal::dec;

    fn expense_in(currency: &str, amount_usd: Option<rust_decimal::Decimal>) -> Expense {
        Expense {
            id: uuid::Uuid::new_v4(),
            user_id: uuid::Uuid::new_v4(),
            date: NaiveDate::from_ymd_opt(2026, 5, 1).unwrap(),
            account: Account::Cash,
            category: "Food".into(),
            amount: dec!(10),
            kind: TransactionKind::Expense,
            currency: currency.into(),
            amount_usd,
            description: String::new(),
        }
    }

    #[test]
    fn test_stats_caption_usd_without_exclusions_is_none() {
        let expenses = vec![expense_in("BYN", Some(dec!(3.55)))];
        assert_eq!(stats_caption(&expenses, AmountKind::Usd, false), None);
    }

    #[test]
    fn test_stats_caption_usd_counts_excluded() {
        let expenses = vec![
            expense_in("BYN", Some(dec!(3.55))),
            expense_in("EUR", None),
        ];
        assert_eq!(
            stats_caption(&expenses, AmountKind::Usd, false).unwrap(),
            "(1 expense excluded, no USD amount)"
        );

        let expenses = vec![
            expense_in("BYN", None),
            expense_in("EUR", None),
            expense_in("PLN", None),
        ];
        assert_eq!(
            stats_caption(&expenses, AmountKind::Usd, false).unwrap(),
            "(3 expenses excluded, no USD amount)"
        );
    }

    #[test]
    fn test_stats_caption_native_single_currency_is_none() {
        let expenses = vec![
            expense_in("BYN", Some(dec!(3.55))),
            expense_in("BYN", None),
        ];
        assert_eq!(stats_caption(&expenses, AmountKind::Native, false), None);
    }

    #[test]
    fn test_stats_caption_native_mixed_shows_usd_fallback() {
        let expenses = vec![
            expense_in("BYN", Some(dec!(3.55))),
            expense_in("EUR", Some(dec!(3.5))),
        ];
        assert_eq!(
            stats_caption(&expenses, AmountKind::Native, true).unwrap(),
            "Mixed currencies (BYN, EUR): showing USD conversion"
        );
    }

    #[test]
    fn test_stats_caption_native_mixed_with_exclusions_combines_notes() {
        let expenses = vec![
            expense_in("BYN", Some(dec!(3.55))),
            expense_in("EUR", None),
            expense_in("USD", Some(dec!(1))),
        ];
        assert_eq!(
            stats_caption(&expenses, AmountKind::Usd, true).unwrap(),
            "Mixed currencies (BYN, EUR, USD): showing USD conversion (1 expense excluded, no USD amount)"
        );
    }

    #[test]
    fn test_render_unconverted() {
        let _guard = super::super::style::lock_style();
        let expenses = vec![Expense {
            id: uuid::Uuid::new_v4(),
            user_id: uuid::Uuid::new_v4(),
            date: NaiveDate::from_ymd_opt(2026, 5, 1).unwrap(),
            account: Account::PaymentCard,
            category: "House".into(),
            amount: dec!(8.4),
            kind: TransactionKind::Expense,
            currency: "EUR".into(),
            amount_usd: None,
            description: "Online order".into(),
        }];
        let out = render_unconverted(&expenses);
        assert_eq!(
            out,
            "Date        Account       Category                  Amount  Description\n\
             2026-05-01  Payment card  House                   8.40 EUR  Online order"
        );
    }

    const HELP: &str = "\
Commands:
  upload <path|url|folder>   import a Monefy CSV or a receipt (PDF, HTML, photo, URL), or a folder
  stats [VIEW] [PERIOD]      overview: totals and spending by category
  items [PERIOD]             receipt items by day and receipt (BYN)
  items top [N]              top products by amount spent (default 10)
  items find <text>          receipt lines whose name contains the text (the rest of the line)
  receipts                   pending receipts, waiting for a matching expense
  unconverted                expenses still missing a USD amount
  help                       show this help
  exit                       quit

VIEW     summary, category, account, timeline [day|week|month|year]
PERIOD   day, week, month, year, with 'last' in front for the previous one ('last month'),
         or one date, or 'from <date> to <date>'
native   stats shows USD by default; 'native' gives the original currencies, USD when mixed.
Dates are YYYY-MM-DD. A period cannot be combined with 'from' or 'to'.

Examples:
  stats last month     stats account native     stats timeline week
  items top 5          items find молоко        upload ~/receipts";

    #[test]
    fn test_render_help() {
        let _guard = style::lock_style();
        let out = render_help();
        assert_eq!(out, HELP);
        assert!(
            out.lines().all(|line| line.chars().count() <= 100),
            "{out}"
        );
    }

    #[test]
    fn test_render_help_is_bold_when_colored() {
        let _guard = style::lock_style();
        style::set_for_test(true);
        let out = render_help();
        style::set_for_test(false);
        assert!(out.starts_with("\x1b[1mCommands:\x1b[0m\n"), "{out}");
        assert!(
            out.contains("\n  \x1b[1mstats\x1b[0m [VIEW] [PERIOD]      overview"),
            "{out}"
        );
        assert!(out.contains("\n\n\x1b[1mExamples:\x1b[0m\n"), "{out}");
    }

    #[test]
    fn test_render_summary_colored_when_enabled() {
        let _guard = super::super::style::lock_style();
        let s = SummaryResponse {
            total_income: dec!(1000.0),
            total_expense: dec!(400.0),
            net: dec!(600.0),
        };
        super::super::style::set_for_test(true);
        let out = render_summary(&s, "USD");
        super::super::style::set_for_test(false);
        assert!(out.contains("\x1b[32m     1000.00 USD\x1b[0m"));
        assert!(out.contains("\x1b[31m      400.00 USD\x1b[0m"));
        assert!(out.contains("\x1b[1m      600.00 USD\x1b[0m"));
        assert!(out.contains("Total income"));
    }

    #[test]
    fn test_render_summary() {
        let s = SummaryResponse {
            total_income: dec!(1000.0),
            total_expense: dec!(400.0),
            net: dec!(600.0),
        };
        let out = render_summary(&s, "BYN");
        assert!(out.contains("1000.00 BYN"));
        assert!(out.contains("400.00 BYN"));
        assert!(out.contains("600.00 BYN"));
    }

    #[test]
    fn test_render_categories() {
        let rows = vec![CategoryBreakdown {
            category: "Food".into(),
            amount: dec!(17.26),
            percentage: dec!(45.5),
        }];
        let out = render_categories(&rows, "USD");
        assert!(out.contains("Category"));
        assert!(out.contains("Food"));
        assert!(out.contains("17.26 USD"));
        assert!(out.contains("45.50%"));
    }

    #[test]
    fn test_render_accounts() {
        let rows = vec![AccountBreakdown {
            account: "Payment card".into(),
            income: dec!(100.0),
            expense: dec!(50.5),
        }];
        let out = render_accounts(&rows, "USD");
        assert!(out.contains("Account"));
        assert!(out.contains("Payment card"));
        assert!(out.contains("100.00 USD"));
        assert!(out.contains("50.50 USD"));
    }

    #[test]
    fn test_render_timeline() {
        let rows = vec![TimelinePoint {
            period: "2026-01-05 - 2026-01-11".into(),
            income: dec!(100.0),
            expense: dec!(50.0),
        }];
        let out = render_timeline(&rows, "USD");
        assert!(out.contains("Period"));
        assert!(out.contains("2026-01-05 - 2026-01-11"));
        assert!(out.contains("100.00 USD"));
        assert!(out.contains("50.00 USD"));
    }

    #[test]
    fn test_bar() {
        assert_eq!(bar(dec!(100)), "█".repeat(20));
        assert_eq!(bar(dec!(56.98)), "█".repeat(11));
        assert_eq!(bar(dec!(13.85)), "█".repeat(3));
        assert_eq!(bar(dec!(0.4)), "█");
        assert_eq!(bar(dec!(150)), "█".repeat(20));
        assert_eq!(bar(dec!(0)), "");
    }

    #[test]
    fn test_render_categories_with_a_bar() {
        let rows = vec![
            CategoryBreakdown {
                category: "Food".into(),
                amount: dec!(113.82),
                percentage: dec!(56.98),
            },
            CategoryBreakdown {
                category: "Gifts".into(),
                amount: dec!(27.67),
                percentage: dec!(13.85),
            },
        ];
        assert_eq!(
            render_categories(&rows, "USD"),
            "Category                  Amount    Share\n\
             Food                  113.82 USD   56.98%  ███████████\n\
             Gifts                  27.67 USD   13.85%  ███"
        );
    }

    #[test]
    fn test_render_timeline_with_a_bar() {
        let rows = vec![
            TimelinePoint {
                period: "2026-04".into(),
                income: dec!(180.81),
                expense: dec!(136.01),
            },
            TimelinePoint {
                period: "2026-05".into(),
                income: dec!(100.25),
                expense: dec!(63.74),
            },
        ];
        assert_eq!(
            render_timeline(&rows, "USD"),
            "Period                           Income       Expense\n\
             2026-04                      180.81 USD    136.01 USD  ████████████████████\n\
             2026-05                      100.25 USD     63.74 USD  █████████"
        );
    }

    #[test]
    fn test_render_timeline_without_expenses_has_no_bar() {
        let rows = vec![TimelinePoint {
            period: "2026-04".into(),
            income: dec!(100.25),
            expense: dec!(0),
        }];
        assert_eq!(
            render_timeline(&rows, "USD"),
            "Period                           Income       Expense\n\
             2026-04                      100.25 USD      0.00 USD"
        );
    }

    #[test]
    fn test_render_pending_receipts() {
        let receipts = vec![Receipt {
            id: uuid::Uuid::new_v4(),
            user_id: uuid::Uuid::new_v4(),
            expense_id: None,
            date: chrono::NaiveDate::from_ymd_opt(2026, 11, 2).unwrap(),
            total: dec!(11.51),
            currency: "BYN".into(),
            account: crate::common::models::Account::PaymentCard,
            fiscal_id: "0000000000000000000000A1".into(),
            items: vec![
                crate::common::models::ReceiptItem {
                    receipt_id: uuid::Uuid::new_v4(),
                    position: 0,
                    code: "1000001".into(),
                    name: "Яблоко РБ 1кг".into(),
                    unit_price: dec!(1.16),
                    quantity: dec!(1.072),
                    discount: dec!(0),
                    total: dec!(1.24),
                },
                crate::common::models::ReceiptItem {
                    receipt_id: uuid::Uuid::new_v4(),
                    position: 1,
                    code: "2000002".into(),
                    name: "Риет-салат".into(),
                    unit_price: dec!(2.99),
                    quantity: dec!(1),
                    discount: dec!(0),
                    total: dec!(2.99),
                },
            ],
        }];
        let out = render_pending_receipts(&receipts);
        assert!(out.contains("Date"));
        assert!(out.contains("2026-11-02"));
        assert!(out.contains("11.51"));
        assert!(out.contains("Payment card"));
    }

    fn date(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn item(
        name: &str,
        unit_price: rust_decimal::Decimal,
        quantity: rust_decimal::Decimal,
        total: rust_decimal::Decimal,
    ) -> crate::common::models::ReceiptItem {
        crate::common::models::ReceiptItem {
            receipt_id: uuid::Uuid::new_v4(),
            position: 0,
            code: "1000001".into(),
            name: name.into(),
            unit_price,
            quantity,
            discount: dec!(0),
            total,
        }
    }

    fn base_receipt() -> Receipt {
        Receipt {
            id: uuid::Uuid::new_v4(),
            user_id: uuid::Uuid::new_v4(),
            expense_id: None,
            date: NaiveDate::from_ymd_opt(2026, 11, 2).unwrap(),
            total: dec!(11.51),
            currency: "BYN".into(),
            account: Account::PaymentCard,
            fiscal_id: "0000000000000000000000A1".into(),
            items: vec![],
        }
    }

    fn expense_with(description: &str, category: &str) -> Expense {
        Expense {
            id: uuid::Uuid::new_v4(),
            user_id: uuid::Uuid::new_v4(),
            date: NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(),
            account: Account::PaymentCard,
            category: category.into(),
            amount: dec!(4.23),
            kind: TransactionKind::Expense,
            currency: "BYN".into(),
            amount_usd: None,
            description: description.into(),
        }
    }

    fn journal_receipts(attached: &Expense, bare: &Expense) -> Vec<Receipt> {
        vec![
            Receipt { date: date("2026-12-14"), total: dec!(4.23), account: Account::PaymentCard, expense_id: Some(attached.id), items: vec![
                item("Яблоко РБ 1кг", dec!(1.16), dec!(1.072), dec!(1.24)),
                item("Риет-салат \"САМОЕ ВРЕМЯ\"(ветч/сыр)140г", dec!(2.99), dec!(1), dec!(2.99)),
            ], ..base_receipt() },
            Receipt { date: date("2026-12-14"), total: dec!(1.39), account: Account::Cash, expense_id: Some(bare.id), items: vec![
                item("ХЛЕБЦЫ ПОЛОЦКИЕ РЖАН.ЭКСТРУЗИОННЫЕ.80Г", dec!(1.39), dec!(1.000), dec!(1.39)),
            ], ..base_receipt() },
        ]
    }

    const JOURNAL_DAY: &str = "2026-12-14  2 receipts  5.62 BYN";
    const JOURNAL_TOTALS: &str = "2 receipts, 3 items, 5.62 BYN";
    const JOURNAL_LINES: &str = "      4.23 BYN  Payment card  Euroopt  Food
        1.16 BYN x 1.072      1.24 BYN  Яблоко РБ 1кг
        2.99 BYN x 1          2.99 BYN  Риет-салат \"САМОЕ ВРЕМЯ\"(ветч/сыр)140г
      1.39 BYN  Cash          House
        1.39 BYN x 1          1.39 BYN  ХЛЕБЦЫ ПОЛОЦКИЕ РЖАН.ЭКСТРУЗИОННЫЕ.80Г";
    const RANKING_HEADER: &str = "  Qty  Bought    Amount BYN  Share   Product";

    fn render_journal(
        receipts: &[Receipt],
        expenses: &HashMap<uuid::Uuid, &Expense>,
        from: Option<NaiveDate>,
        to: Option<NaiveDate>,
    ) -> String {
        render_item_journal(&analytics::journal(receipts), expenses, from, to)
    }

    fn two_expenses<'a>(attached: &'a Expense, bare: &'a Expense) -> HashMap<uuid::Uuid, &'a Expense> {
        HashMap::from([(attached.id, attached), (bare.id, bare)])
    }

    #[test]
    fn test_range_label() {
        let (from, to) = (date("2026-12-01"), date("2026-12-31"));
        assert_eq!(range_label(None, None), "for all dates");
        assert_eq!(range_label(Some(from), None), "from 2026-12-01");
        assert_eq!(range_label(None, Some(to)), "until 2026-12-31");
        assert_eq!(range_label(Some(from), Some(to)), "2026-12-01 - 2026-12-31");
        assert_eq!(range_label(Some(to), Some(to)), "2026-12-31");
    }

    #[test]
    fn test_money_rounds_and_counts() {
        assert_eq!(money(dec!(1.016)), "1.02");
        assert_eq!(money(dec!(5)), "5.00");
        assert_eq!(money(dec!(38.20)), "38.20");
        assert_eq!(count(1, "receipt"), "1 receipt");
        assert_eq!(count(2, "receipt"), "2 receipts");
    }

    #[test]
    fn test_render_item_journal() {
        let _guard = super::super::style::lock_style();
        let attached = expense_with("Euroopt", "Food");
        let bare = expense_with("", "House");
        let receipts = journal_receipts(&attached, &bare);
        let expenses = two_expenses(&attached, &bare);
        let out = render_journal(&receipts, &expenses, Some(date("2026-12-14")), Some(date("2026-12-14")));
        assert_eq!(
            out,
            format!("Receipts 2026-12-14\n\n{JOURNAL_DAY}\n{JOURNAL_LINES}\n\n{JOURNAL_TOTALS}")
        );
    }

    #[test]
    fn test_render_item_journal_range_titles() {
        let _guard = super::super::style::lock_style();
        let attached = expense_with("Euroopt", "Food");
        let bare = expense_with("", "House");
        let receipts = journal_receipts(&attached, &bare);
        let expenses = two_expenses(&attached, &bare);
        assert!(render_journal(&receipts, &expenses, Some(date("2026-12-01")), None).starts_with("Receipts from 2026-12-01\n"));
        assert!(render_journal(&receipts, &expenses, None, Some(date("2026-12-31"))).starts_with("Receipts until 2026-12-31\n"));
        assert!(render_journal(&receipts, &expenses, None, None).starts_with("Receipts for all dates\n"));
        assert!(render_journal(&receipts, &expenses, Some(date("2026-12-01")), Some(date("2026-12-31"))).starts_with("Receipts 2026-12-01 - 2026-12-31\n"));
    }

    #[test]
    fn test_render_item_journal_pending_and_colored() {
        let _guard = super::super::style::lock_style();
        let attached = expense_with("Euroopt", "Food");
        let bare = expense_with("", "House");
        let mut receipts = journal_receipts(&attached, &bare);
        receipts[1].expense_id = None;
        let expenses = two_expenses(&attached, &bare);
        let plain = render_journal(&receipts, &expenses, None, None);
        assert_eq!(
            plain,
            format!(
                "Receipts for all dates\n\n{JOURNAL_DAY}\n{}\n\n{JOURNAL_TOTALS} (1 pending, 1.39 BYN)",
                JOURNAL_LINES.replace("House", "pending")
            )
        );

        super::super::style::set_for_test(true);
        let colored = render_journal(&receipts, &expenses, None, None);
        super::super::style::set_for_test(false);
        assert_eq!(
            colored,
            format!(
                "Receipts for all dates\n\n\x1b[1m{JOURNAL_DAY}\x1b[0m\n{}\n\n\x1b[1m{JOURNAL_TOTALS} (1 pending, 1.39 BYN)\x1b[0m",
                JOURNAL_LINES.replace("House", "\x1b[90mpending\x1b[0m")
            )
        );
    }

    #[test]
    fn test_render_item_journal_keeps_price_precision_and_normalizes_quantity() {
        let _guard = super::super::style::lock_style();
        let attached = expense_with("Euroopt", "Food");
        let name = format!("{}МОЛОКО ПИТ.УЛЬТРАПАСТ.ЯСЬ БЕЛОУС 3.2% 1Л", "X".repeat(30));
        assert_eq!(name.chars().count(), 70);
        let receipts = [Receipt { date: date("2026-12-14"), total: dec!(1.66), account: Account::PaymentCard, expense_id: Some(attached.id), items: vec![
            item(&name, dec!(0.829), dec!(2.000), dec!(1.66)),
        ], ..base_receipt() }];
        let expenses = HashMap::from([(attached.id, &attached)]);
        let out = render_journal(&receipts, &expenses, None, None);
        assert_eq!(
            out,
            format!(
                "Receipts for all dates\n\n2026-12-14  1 receipt  1.66 BYN\n      1.66 BYN  Payment card  Euroopt  Food\n       0.829 BYN x 2          1.66 BYN  {name}\n\n1 receipt, 1 item, 1.66 BYN"
            )
        );
    }

    #[test]
    fn test_render_item_journal_without_an_expense_omits_the_details() {
        let _guard = super::super::style::lock_style();
        let attached = expense_with("Euroopt", "Food");
        let bare = expense_with("", "House");
        let receipts = journal_receipts(&attached, &bare);
        let out = render_journal(&receipts, &HashMap::new(), None, None);
        assert!(out.contains("\n      4.23 BYN  Payment card\n"), "{out}");
        assert!(out.contains("\n      1.39 BYN  Cash\n"), "{out}");
        assert!(!out.contains("pending"), "{out}");
    }

    #[test]
    fn test_render_item_journal_separates_days() {
        let _guard = super::super::style::lock_style();
        let mut receipts = journal_receipts(&expense_with("Euroopt", "Food"), &expense_with("", "House"));
        receipts[1].date = date("2026-12-15");
        let out = render_journal(&receipts, &HashMap::new(), None, None);
        assert_eq!(out.lines().filter(|line| line.is_empty()).count(), 3, "{out}");
        assert!(out.contains("\n2026-12-14  1 receipt  4.23 BYN\n"), "{out}");
        assert!(out.contains("\n\n2026-12-15  1 receipt  1.39 BYN\n"), "{out}");
        assert!(out.ends_with("\n\n2 receipts, 3 items, 5.62 BYN"), "{out}");
    }

    #[test]
    fn test_render_top_products() {
        let _guard = super::super::style::lock_style();
        let name = "МОЛОКО ПИТ.УЛЬТРАПАСТ.ЯСЬ БЕЛОУС 3.2% 1Л";
        let top = |total_products| analytics::TopProducts {
            products: vec![analytics::ProductTotal {
                name: name.into(),
                quantity: dec!(4.000),
                purchases: 2,
                amount: dec!(11.96),
                share: dec!(14.2),
            }],
            total_products,
            shown_amount: dec!(38.20),
            total_amount: dec!(84.10),
        };
        let (from, to) = (Some(date("2026-12-01")), Some(date("2026-12-31")));
        assert_eq!(
            render_top_products(&top(87), Some("молоко"), from, to),
            format!(
                "Top products matching \"молоко\" 2026-12-01 - 2026-12-31\n\n{RANKING_HEADER}\n    4       2     11.96 BYN   14.2%  {name}\n\nTop 1 of 87 products, 38.20 of 84.10 BYN"
            )
        );
        let single = analytics::TopProducts {
            total_products: 1,
            shown_amount: dec!(11.96),
            total_amount: dec!(11.96),
            ..top(1)
        };
        assert_eq!(
            render_top_products(&single, None, from, to),
            format!(
                "Top products 2026-12-01 - 2026-12-31\n\n{RANKING_HEADER}\n    4       2     11.96 BYN   14.2%  {name}\n\n1 product, 11.96 BYN"
            )
        );
        assert!(render_top_products(&top(87), None, None, None).starts_with("Top products for all dates\n"));
        assert!(render_top_products(&top(87), Some("молоко"), None, None).starts_with("Top products matching \"молоко\" for all dates\n"));

        super::super::style::set_for_test(true);
        let colored = render_top_products(&top(87), None, None, None);
        super::super::style::set_for_test(false);
        assert_eq!(
            colored,
            format!("Top products for all dates\n\n\x1b[1m{RANKING_HEADER}\x1b[0m\n    4       2     11.96 BYN   14.2%  {name}\n\nTop 1 of 87 products, 38.20 of 84.10 BYN")
        );
    }

    #[test]
    fn test_render_top_products_wide_cells() {
        let _guard = super::super::style::lock_style();
        let product = |name: &str, quantity, bought, amount, share| analytics::ProductTotal {
            name: name.into(),
            quantity,
            purchases: bought,
            amount,
            share,
        };
        let top = analytics::TopProducts {
            products: vec![
                product("А", dec!(1000.5), 1234, dec!(123456.789), dec!(100)),
                product("Б", dec!(0.075), 1, dec!(0), dec!(0.05)),
            ],
            total_products: 2,
            shown_amount: dec!(123456.79),
            total_amount: dec!(123456.79),
        };
        assert_eq!(
            render_top_products(&top, None, None, None),
            format!("Top products for all dates\n\n{RANKING_HEADER}\n1000.5    1234  123456.79 BYN  100.0%  А\n0.075       1      0.00 BYN    0.0%  Б\n\n2 products, 123456.79 BYN")
        );
    }

    #[test]
    fn test_render_found_items() {
        let _guard = super::super::style::lock_style();
        let mut receipt = base_receipt();
        receipt.date = date("2026-12-03");
        receipt.items = vec![
            item("МОЛОКО ПИТ.УЛЬТРАПАСТ.ЯСЬ БЕЛОУС 3.2% 1Л", dec!(2.98), dec!(1), dec!(2.98)),
            item("ХЛЕБЦЫ", dec!(1.39), dec!(1.000), dec!(1.39)),
        ];
        let second = Receipt { date: date("2026-12-05"), items: vec![
            item("МОЛОКО ДЕТ.ДЕПИ 3.2% 250МЛ", dec!(0.82), dec!(1.000), dec!(0.82)),
        ], ..base_receipt() };
        let receipts = [receipt, second];
        let out = render_found_items(&analytics::find_items(&receipts, "молоко"), "молоко", Some(date("2026-12-01")), Some(date("2026-12-31")));
        assert_eq!(
            out,
            concat!(
                "Items matching \"молоко\" 2026-12-01 - 2026-12-31\n",
                "\n",
                "2026-12-03      2.98 BYN x 1          2.98 BYN  МОЛОКО ПИТ.УЛЬТРАПАСТ.ЯСЬ БЕЛОУС 3.2% 1Л\n",
                "2026-12-05      0.82 BYN x 1          0.82 BYN  МОЛОКО ДЕТ.ДЕПИ 3.2% 250МЛ\n",
                "\n",
                "2 lines, 3.80 BYN",
            )
        );
        let out = render_found_items(&analytics::find_items(&receipts, "дет"), "дет", None, None);
        assert_eq!(
            out,
            concat!(
                "Items matching \"дет\" for all dates\n",
                "\n",
                "2026-12-05      0.82 BYN x 1          0.82 BYN  МОЛОКО ДЕТ.ДЕПИ 3.2% 250МЛ\n",
                "\n",
                "1 line, 0.82 BYN",
            )
        );
    }

    fn receipt_outcome(status: ReceiptStatus, expense_id: Option<uuid::Uuid>) -> UploadOutcome {
        UploadOutcome::Receipt(ReceiptReport {
            status,
            date: date("2026-11-02"),
            total: dec!(11.51),
            currency: "BYN".into(),
            item_count: 4,
            expense_id,
        })
    }

    fn csv_outcome(imported: usize, duplicates: usize, receipts_attached: usize) -> UploadOutcome {
        UploadOutcome::Csv(ImportReport {
            imported,
            duplicates,
            receipts_attached,
        })
    }

    fn folder_report(
        files: usize,
        receipts: usize,
        expenses: usize,
        duplicates: usize,
        not_imported: usize,
    ) -> FolderReport {
        FolderReport {
            files,
            receipts,
            expenses,
            duplicates,
            not_imported,
            converted: 0,
            skipped: 0,
        }
    }

    #[test]
    fn test_render_folder_header() {
        assert_eq!(
            render_folder_header("receipts", 4, 0),
            "Importing 4 files from receipts"
        );
        assert_eq!(
            render_folder_header("/r", 4, 2),
            "Importing 4 files from /r (2 subfolders skipped)"
        );
        assert_eq!(
            render_folder_header("/r", 1, 1),
            "Importing 1 file from /r (1 subfolder skipped)"
        );
        assert_eq!(
            render_folder_header("receipts", 0, 0),
            "No files to import in 'receipts'."
        );
        assert_eq!(
            render_folder_header("receipts", 0, 3),
            "No files to import in 'receipts' (3 subfolders skipped)."
        );
    }

    #[test]
    fn test_folder_file_line_receipts() {
        let expense_id = uuid::Uuid::new_v4();
        let pad = " ".repeat(17);
        assert_eq!(
            folder_file_line(
                "check.pdf",
                &receipt_outcome(ReceiptStatus::Attached, Some(expense_id))
            ),
            format!("check.pdf{pad}receipt 2026-11-02, 11.51 BYN, 4 items, attached to matching expense")
        );
        assert_eq!(
            folder_file_line("check.pdf", &receipt_outcome(ReceiptStatus::Pending, None)),
            format!("check.pdf{pad}receipt 2026-11-02, 11.51 BYN, 4 items, pending")
        );
        assert_eq!(
            folder_file_line("check.pdf", &receipt_outcome(ReceiptStatus::Duplicate, None)),
            format!("check.pdf{pad}receipt already uploaded: 2026-11-02, 11.51 BYN (still pending)")
        );
        assert_eq!(
            folder_file_line(
                "check.pdf",
                &receipt_outcome(ReceiptStatus::Duplicate, Some(expense_id))
            ),
            format!("check.pdf{pad}receipt already uploaded: 2026-11-02, 11.51 BYN (attached to an expense)")
        );
        let UploadOutcome::Receipt(report) = receipt_outcome(ReceiptStatus::Pending, None) else {
            unreachable!()
        };
        let single = UploadOutcome::Receipt(ReceiptReport {
            item_count: 1,
            ..report
        });
        assert_eq!(
            folder_file_line("check.pdf", &single),
            format!("check.pdf{pad}receipt 2026-11-02, 11.51 BYN, 1 item, pending")
        );
    }

    #[test]
    fn test_folder_file_line_csv() {
        assert_eq!(
            folder_file_line("monefy.csv", &csv_outcome(41, 0, 0)),
            format!("monefy.csv{}41 expenses imported", " ".repeat(16))
        );
        assert_eq!(
            folder_file_line("rows.csv", &csv_outcome(1, 2, 1)),
            format!(
                "rows.csv{}1 expense imported, 2 duplicates, 1 pending receipt attached",
                " ".repeat(18)
            )
        );
        assert_eq!(
            folder_file_line("monefy.csv", &csv_outcome(0, 41, 0)),
            format!("monefy.csv{}0 expenses imported, 41 duplicates", " ".repeat(16))
        );
    }

    #[test]
    fn test_folder_file_line_keeps_two_spaces_after_a_long_name() {
        let name = "photo_2026-12-15_18-34-02.jpg";
        assert_eq!(name.len(), 29);
        assert_eq!(
            folder_file_line(name, &csv_outcome(2, 0, 0)),
            format!("{name}  2 expenses imported")
        );
    }

    #[test]
    fn test_error_text_drops_the_web_prefix() {
        assert_eq!(
            error_text(&AppError::BadRequest("unknown command".into())),
            "unknown command"
        );
        assert_eq!(
            error_text(&AppError::Validation("invalid email".into())),
            "invalid email"
        );
        assert_eq!(
            error_text(&AppError::Conflict("email already registered".into())),
            "email already registered"
        );
        assert_eq!(
            error_text(&AppError::Unauthorized),
            "wrong email or password"
        );
    }

    #[test]
    fn test_error_text_keeps_the_prefix_of_a_system_error() {
        assert_eq!(
            error_text(&AppError::Internal("disk".into())),
            "internal error: disk"
        );
        assert_eq!(
            error_text(&AppError::Database("locked".into())),
            "database error: locked"
        );
        assert_eq!(
            error_text(&AppError::ExternalApi("nbrb".into())),
            "external api error: nbrb"
        );
        assert_eq!(
            error_text(&AppError::NotFound("expense".into())),
            "not found: expense"
        );
    }

    #[test]
    fn test_folder_failure_and_stop_lines() {
        let error = AppError::BadRequest("expected at least 8 columns, got 1".into());
        assert_eq!(
            folder_failure_line("notes.txt", &error),
            format!(
                "notes.txt{}not imported: expected at least 8 columns, got 1",
                " ".repeat(17)
            )
        );
        assert_eq!(
            folder_stop_line("photo4.jpg", 4, 12),
            "Stopped at 'photo4.jpg' (file 4 of 12)."
        );
    }

    #[test]
    fn test_render_folder_summary() {
        let _guard = style::lock_style();
        let full = FolderReport {
            files: 4,
            receipts: 1,
            expenses: 41,
            duplicates: 1,
            not_imported: 1,
            converted: 41,
            skipped: 0,
        };
        assert_eq!(
            render_folder_summary(&full),
            "4 files: 1 receipt imported, 41 expenses imported, 1 duplicate, 1 file not imported\n\
             Converted 41 expenses to USD"
        );
        let unconverted = FolderReport {
            skipped: 1,
            ..folder_report(3, 2, 0, 0, 0)
        };
        assert_eq!(
            render_folder_summary(&unconverted),
            "3 files: 2 receipts imported\n\
             Converted 0 expenses to USD, 1 left unconverted (will retry on next upload)"
        );
        assert_eq!(
            render_folder_summary(&folder_report(1, 0, 0, 0, 0)),
            "1 file: nothing imported"
        );
        assert_eq!(
            render_folder_summary(&folder_report(1, 0, 0, 0, 1)),
            "1 file: 1 file not imported"
        );
        assert_eq!(
            render_folder_summary(&folder_report(2, 0, 0, 2, 0)),
            "2 files: 2 duplicates"
        );
        let singular = FolderReport {
            files: 1,
            receipts: 1,
            expenses: 1,
            duplicates: 1,
            not_imported: 1,
            converted: 1,
            skipped: 0,
        };
        assert_eq!(
            render_folder_summary(&singular),
            "1 file: 1 receipt imported, 1 expense imported, 1 duplicate, 1 file not imported\n\
             Converted 1 expenses to USD"
        );
    }

    #[test]
    fn test_render_folder_summary_is_bold_when_colored() {
        let _guard = style::lock_style();
        style::set_for_test(true);
        let out = render_folder_summary(&folder_report(1, 1, 0, 0, 0));
        style::set_for_test(false);
        assert_eq!(out, "\x1b[1m1 file: 1 receipt imported\x1b[0m");
    }
}
