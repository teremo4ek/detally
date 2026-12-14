use std::collections::BTreeSet;

use crate::common::models::{
    AccountBreakdown, CategoryBreakdown, Expense, Receipt, SummaryResponse, TimelinePoint,
};
use crate::common::services::analytics_service::AmountKind;

use super::style;

pub fn render_help() -> String {
    let commands = [
        ("upload <path|url>", "import a Monefy CSV, Euroopt PDF/HTML receipt, receipt photo, or receipt URL"),
        ("stats [from <date>] [to <date>]", "overview: summary + category breakdown"),
        ("stats summary [from <date>] [to <date>]", "totals"),
        ("stats category [from <date>] [to <date>]", "spending by category"),
        ("stats account [from <date>] [to <date>]", "income/expense by account"),
        ("stats timeline [day|week|month|year] [from <date>] [to <date>]", "spending over time"),
        ("receipts", "show pending receipts (waiting for a matching CSV import)"),
        ("unconverted", "show expenses still missing a USD amount"),
        ("help", "show this help"),
        ("exit", "quit"),
    ];
    let mut lines = vec![style::bold("Commands:")];
    for (name, desc) in commands {
        let verb = name.split(' ').next().unwrap_or(name);
        let rest = &name[verb.len()..];
        lines.push(format!(
            "  {}{}  {}",
            style::bold(verb),
            format_args!("{:<width$}", rest, width = 62 - verb.len()),
            desc
        ));
    }
    lines.push("Dates are YYYY-MM-DD.".into());
    lines.push("Amounts are in USD; add 'native' for original currencies.".into());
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
        lines.push(format!(
            "{:<18}{:>10.2} {}{:>8.2}%",
            row.category, row.amount, currency, row.percentage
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
    for row in rows {
        lines.push(format!(
            "{:<25}{:>10.2} {}{:>10.2} {}",
            row.period, row.income, currency, row.expense, currency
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::models::{Account, TransactionKind};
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

    #[test]
    fn test_render_help_matches_legacy_layout() {
        let _guard = super::super::style::lock_style();
        let out = render_help();
        let expected = "\
Commands:
  upload <path|url>                                               import a Monefy CSV, Euroopt PDF/HTML receipt, receipt photo, or receipt URL
  stats [from <date>] [to <date>]                                 overview: summary + category breakdown
  stats summary [from <date>] [to <date>]                         totals
  stats category [from <date>] [to <date>]                        spending by category
  stats account [from <date>] [to <date>]                         income/expense by account
  stats timeline [day|week|month|year] [from <date>] [to <date>]  spending over time
  receipts                                                        show pending receipts (waiting for a matching CSV import)
  unconverted                                                     show expenses still missing a USD amount
  help                                                            show this help
  exit                                                            quit
Dates are YYYY-MM-DD.
Amounts are in USD; add 'native' for original currencies.";
        assert_eq!(out, expected);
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
}
