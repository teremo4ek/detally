use std::collections::BTreeSet;

use crate::common::models::{
    AccountBreakdown, CategoryBreakdown, Expense, Receipt, SummaryResponse, TimelinePoint,
};
use crate::common::services::analytics_service::AmountKind;

use super::style;

pub fn render_help() -> String {
    let commands = [
        ("upload <path|url>", "import a Monefy CSV, Euroopt PDF/HTML receipt, or receipt URL"),
        ("stats [from <date>] [to <date>]", "overview: summary + category breakdown"),
        ("stats summary [from <date>] [to <date>]", "totals"),
        ("stats category [from <date>] [to <date>]", "spending by category"),
        ("stats account [from <date>] [to <date>]", "income/expense by account"),
        ("stats timeline [day|week|month|year] [from <date>] [to <date>]", "spending over time"),
        ("receipts", "show pending receipts (waiting for a matching CSV import)"),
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

pub fn stats_caption(expenses: &[Expense], kind: AmountKind) -> Option<String> {
    match kind {
        AmountKind::Usd => {
            let excluded = expenses.iter().filter(|e| e.amount_usd.is_none()).count();
            if excluded > 0 {
                let noun = if excluded == 1 { "expense" } else { "expenses" };
                Some(format!(
                    "All amounts in USD ({excluded} {noun} excluded, no USD amount)"
                ))
            } else {
                Some("All amounts in USD".into())
            }
        }
        AmountKind::Native => {
            let currencies: BTreeSet<&str> = expenses.iter().map(|e| e.currency.as_str()).collect();
            if currencies.len() > 1 {
                let list = currencies.into_iter().collect::<Vec<_>>().join(", ");
                Some(format!(
                    "Mixed currencies ({list}): native sums are not comparable"
                ))
            } else {
                None
            }
        }
    }
}

pub fn render_summary(s: &SummaryResponse) -> String {
    let lines = [
        format!(
            "{}{}",
            format_args!("{:<14}", "Total income"),
            style::green(&format!("{:>12.2}", s.total_income))
        ),
        format!(
            "{}{}",
            format_args!("{:<14}", "Total expense"),
            style::red(&format!("{:>12.2}", s.total_expense))
        ),
        format!(
            "{}{}",
            format_args!("{:<14}", "Net"),
            style::bold(&format!("{:>12.2}", s.net))
        ),
    ];
    lines.join("\n")
}

pub fn render_categories(rows: &[CategoryBreakdown]) -> String {
    let mut lines = vec![style::bold(&format!(
        "{:<18}{:>10}{:>9}",
        "Category", "Amount", "Share"
    ))];
    for row in rows {
        lines.push(format!(
            "{:<18}{:>10.2}{:>8.2}%",
            row.category, row.amount, row.percentage
        ));
    }
    lines.join("\n")
}

pub fn render_accounts(rows: &[AccountBreakdown]) -> String {
    let mut lines = vec![style::bold(&format!(
        "{:<14}{:>10}{:>10}",
        "Account", "Income", "Expense"
    ))];
    for row in rows {
        lines.push(format!(
            "{:<14}{:>10.2}{:>10.2}",
            row.account, row.income, row.expense
        ));
    }
    lines.join("\n")
}

pub fn render_timeline(rows: &[TimelinePoint]) -> String {
    let mut lines = vec![style::bold(&format!(
        "{:<25}{:>10}{:>10}",
        "Period", "Income", "Expense"
    ))];
    for row in rows {
        lines.push(format!(
            "{:<25}{:>10.2}{:>10.2}",
            row.period, row.income, row.expense
        ));
    }
    lines.join("\n")
}

pub fn render_pending_receipts(receipts: &[Receipt]) -> String {
    let mut lines = vec![style::bold(&format!(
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
    use rust_decimal::dec;

    #[test]
    fn test_render_help_matches_legacy_layout() {
        let _guard = super::super::style::lock_style();
        let out = render_help();
        let expected = "\
Commands:
  upload <path|url>                                               import a Monefy CSV, Euroopt PDF/HTML receipt, or receipt URL
  stats [from <date>] [to <date>]                                 overview: summary + category breakdown
  stats summary [from <date>] [to <date>]                         totals
  stats category [from <date>] [to <date>]                        spending by category
  stats account [from <date>] [to <date>]                         income/expense by account
  stats timeline [day|week|month|year] [from <date>] [to <date>]  spending over time
  receipts                                                        show pending receipts (waiting for a matching CSV import)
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
        let out = render_summary(&s);
        super::super::style::set_for_test(false);
        assert!(out.contains("\x1b[32m     1000.00\x1b[0m"));
        assert!(out.contains("\x1b[31m      400.00\x1b[0m"));
        assert!(out.contains("\x1b[1m      600.00\x1b[0m"));
        assert!(out.contains("Total income"));
    }

    #[test]
    fn test_render_summary() {
        let s = SummaryResponse {
            total_income: dec!(1000.0),
            total_expense: dec!(400.0),
            net: dec!(600.0),
        };
        let out = render_summary(&s);
        assert!(out.contains("1000.00"));
        assert!(out.contains("400.00"));
        assert!(out.contains("600.00"));
    }

    #[test]
    fn test_render_categories() {
        let rows = vec![CategoryBreakdown {
            category: "Food".into(),
            amount: dec!(17.26),
            percentage: dec!(45.5),
        }];
        let out = render_categories(&rows);
        assert!(out.contains("Category"));
        assert!(out.contains("Food"));
        assert!(out.contains("17.26"));
        assert!(out.contains("45.50%"));
    }

    #[test]
    fn test_render_accounts() {
        let rows = vec![AccountBreakdown {
            account: "Payment card".into(),
            income: dec!(100.0),
            expense: dec!(50.5),
        }];
        let out = render_accounts(&rows);
        assert!(out.contains("Account"));
        assert!(out.contains("Payment card"));
        assert!(out.contains("100.00"));
        assert!(out.contains("50.50"));
    }

    #[test]
    fn test_render_timeline() {
        let rows = vec![TimelinePoint {
            period: "2026-01-05 - 2026-01-11".into(),
            income: dec!(100.0),
            expense: dec!(50.0),
        }];
        let out = render_timeline(&rows);
        assert!(out.contains("Period"));
        assert!(out.contains("2026-01-05 - 2026-01-11"));
        assert!(out.contains("100.00"));
        assert!(out.contains("50.00"));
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
