use chrono::{Datelike, Duration, Months, NaiveDate};
use rust_decimal::{Decimal, dec};
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

use crate::common::error::{AppError, AppResult};
use crate::common::models::{Expense, Receipt, ReceiptItem, TransactionKind};
use crate::common::models::dto::{
    AccountBreakdown, CategoryBreakdown, SummaryResponse, TimelinePoint,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmountKind {
    Native,
    Usd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupBy {
    Day,
    Week,
    Month,
    Year,
}

impl GroupBy {
    pub fn parse(value: &str) -> Option<GroupBy> {
        match value {
            "day" => Some(GroupBy::Day),
            "week" => Some(GroupBy::Week),
            "month" => Some(GroupBy::Month),
            "year" => Some(GroupBy::Year),
            _ => None,
        }
    }
}

pub fn period_bounds(
    unit: GroupBy,
    last: bool,
    today: NaiveDate,
) -> AppResult<(NaiveDate, NaiveDate)> {
    let out_of_range = || AppError::Internal("period out of range".into());
    match unit {
        GroupBy::Day => {
            let start = if last { shift_days(today, -1)? } else { today };
            Ok((start, start))
        }
        GroupBy::Week => {
            let monday = monday_of(today);
            let monday = if last { shift_days(monday, -7)? } else { monday };
            Ok((monday, shift_days(monday, 6)?))
        }
        GroupBy::Month | GroupBy::Year => {
            let months = Months::new(if unit == GroupBy::Year { 12 } else { 1 });
            let month = if unit == GroupBy::Year { 1 } else { today.month() };
            let first = NaiveDate::from_ymd_opt(today.year(), month, 1).ok_or_else(out_of_range)?;
            let first = if last {
                first.checked_sub_months(months)
            } else {
                Some(first)
            }
            .ok_or_else(out_of_range)?;
            let next = first.checked_add_months(months).ok_or_else(out_of_range)?;
            Ok((first, shift_days(next, -1)?))
        }
    }
}

fn shift_days(date: NaiveDate, days: i64) -> AppResult<NaiveDate> {
    date.checked_add_signed(Duration::days(days))
        .ok_or_else(|| AppError::Internal("period out of range".into()))
}

fn amount_of(e: &Expense, kind: AmountKind) -> Option<Decimal> {
    match kind {
        AmountKind::Native => Some(e.amount),
        AmountKind::Usd => e.amount_usd,
    }
}

pub fn summary(expenses: &[Expense], kind: AmountKind) -> SummaryResponse {
    let total_income: Decimal = expenses
        .iter()
        .filter(|e| e.kind == TransactionKind::Income)
        .filter_map(|e| amount_of(e, kind))
        .sum();
    let total_expense: Decimal = expenses
        .iter()
        .filter(|e| e.kind == TransactionKind::Expense)
        .filter_map(|e| amount_of(e, kind))
        .sum();

    SummaryResponse {
        total_income,
        total_expense,
        net: total_income - total_expense,
    }
}

pub fn by_category(expenses: &[Expense], kind: AmountKind) -> Vec<CategoryBreakdown> {
    let mut by_cat: HashMap<String, Decimal> = HashMap::new();
    let mut total = Decimal::ZERO;
    for e in expenses.iter().filter(|e| e.kind == TransactionKind::Expense) {
        let Some(amount) = amount_of(e, kind) else {
            continue;
        };
        *by_cat.entry(e.category.clone()).or_default() += amount;
        total += amount;
    }

    let mut result: Vec<CategoryBreakdown> = by_cat
        .into_iter()
        .map(|(category, amount)| {
            let percentage = if total > Decimal::ZERO {
                (amount / total * dec!(100)).round_dp(2)
            } else {
                Decimal::ZERO
            };
            CategoryBreakdown {
                category,
                amount,
                percentage,
            }
        })
        .collect();

    result.sort_by_key(|b| std::cmp::Reverse(b.amount));
    result
}

pub fn by_account(expenses: &[Expense], kind: AmountKind) -> Vec<AccountBreakdown> {
    let mut by_acc: HashMap<String, AccountBreakdown> = HashMap::new();

    for e in expenses {
        let Some(amount) = amount_of(e, kind) else {
            continue;
        };
        let entry = by_acc
            .entry(e.account.to_string())
            .or_insert(AccountBreakdown {
                account: e.account.to_string(),
                income: Decimal::ZERO,
                expense: Decimal::ZERO,
            });

        if e.kind == TransactionKind::Income {
            entry.income += amount;
        } else {
            entry.expense += amount;
        }
    }

    let mut result: Vec<AccountBreakdown> = by_acc.into_values().collect();
    result.sort_by_key(|b| std::cmp::Reverse(b.income));
    result
}

pub fn timeline(expenses: &[Expense], group_by: GroupBy, kind: AmountKind) -> Vec<TimelinePoint> {
    let mut points: HashMap<String, (Decimal, Decimal)> = HashMap::new();

    for e in expenses {
        let Some(amount) = amount_of(e, kind) else {
            continue;
        };
        let period = match group_by {
            GroupBy::Day => e.date.to_string(),
            GroupBy::Week => week_key(e.date),
            GroupBy::Month => format!("{:04}-{:02}", e.date.year(), e.date.month()),
            GroupBy::Year => format!("{:04}", e.date.year()),
        };

        let entry = points.entry(period).or_default();
        if e.kind == TransactionKind::Income {
            entry.0 += amount;
        } else {
            entry.1 += amount;
        }
    }

    let mut result: Vec<TimelinePoint> = points
        .into_iter()
        .map(|(period, (income, expense))| TimelinePoint {
            period,
            income,
            expense,
        })
        .collect();

    result.sort_by(|a, b| a.period.cmp(&b.period));
    result
}

fn week_key(date: NaiveDate) -> String {
    let monday = monday_of(date);
    format!("{} - {}", monday, monday + Duration::days(6))
}

fn monday_of(date: NaiveDate) -> NaiveDate {
    date - Duration::days(date.weekday().num_days_from_monday() as i64)
}

pub struct ItemMatch<'a> {
    pub receipt: &'a Receipt,
    pub item: &'a ReceiptItem,
}

pub struct DayGroup<'a> {
    pub date: NaiveDate,
    pub receipts: Vec<&'a Receipt>,
    pub total: Decimal,
}

pub struct ItemJournal<'a> {
    pub days: Vec<DayGroup<'a>>,
    pub receipts: usize,
    pub items: usize,
    pub total: Decimal,
    pub pending: usize,
    pub pending_total: Decimal,
}

pub fn journal(receipts: &[Receipt]) -> ItemJournal<'_> {
    let mut out = ItemJournal {
        days: Vec::new(),
        receipts: receipts.len(),
        items: 0,
        total: Decimal::ZERO,
        pending: 0,
        pending_total: Decimal::ZERO,
    };
    for day in receipts.chunk_by(|a, b| a.date == b.date) {
        out.items += day.iter().map(|r| r.items.len()).sum::<usize>();
        for receipt in day {
            out.total += receipt.total;
            if receipt.expense_id.is_none() {
                out.pending += 1;
                out.pending_total += receipt.total;
            }
        }
        out.days.push(DayGroup {
            date: day[0].date,
            receipts: day.iter().collect(),
            total: day.iter().map(|r| r.total).sum(),
        });
    }
    out
}

pub struct FoundItems<'a> {
    pub lines: Vec<ItemMatch<'a>>,
    pub total: Decimal,
}

pub fn find_items<'a>(receipts: &'a [Receipt], needle: &str) -> FoundItems<'a> {
    let mut total = Decimal::ZERO;
    let lines = item_lines(receipts, Some(needle))
        .inspect(|line| total += line.item.total)
        .collect();
    FoundItems { lines, total }
}

pub struct ProductTotal {
    pub name: String,
    pub quantity: Decimal,
    pub purchases: usize,
    pub amount: Decimal,
    pub share: Decimal,
}

pub struct TopProducts {
    pub products: Vec<ProductTotal>,
    pub total_products: usize,
    pub shown_amount: Decimal,
    pub total_amount: Decimal,
}

#[derive(Default)]
struct ProductCount {
    name: String,
    quantity: Decimal,
    purchases: usize,
    amount: Decimal,
    last_receipt: Option<Uuid>,
}

pub fn top_products(receipts: &[Receipt], needle: Option<&str>, limit: usize) -> TopProducts {
    let mut counts: BTreeMap<String, ProductCount> = BTreeMap::new();
    let mut total_amount = Decimal::ZERO;
    for line in item_lines(receipts, needle) {
        total_amount += line.item.total;
        let count = counts
            .entry(line.item.name.to_lowercase())
            .or_insert_with(|| ProductCount {
                name: line.item.name.clone(),
                ..Default::default()
            });
        if count.last_receipt != Some(line.receipt.id) {
            count.purchases += 1;
            count.last_receipt = Some(line.receipt.id);
        }
        count.quantity += line.item.quantity;
        count.amount += line.item.total;
    }

    let total_products = counts.len();
    let mut products: Vec<ProductTotal> = counts
        .into_values()
        .map(|count| {
            let share = if total_amount > Decimal::ZERO {
                (count.amount / total_amount * dec!(100)).round_dp(1)
            } else {
                Decimal::ZERO
            };
            ProductTotal {
                name: count.name,
                quantity: count.quantity,
                purchases: count.purchases,
                amount: count.amount,
                share,
            }
        })
        .collect();
    products.sort_by(|a, b| b.amount.cmp(&a.amount).then_with(|| a.name.cmp(&b.name)));
    products.truncate(limit);
    let shown_amount = products.iter().map(|p| p.amount).sum();
    TopProducts {
        products,
        total_products,
        shown_amount,
        total_amount,
    }
}

fn item_lines<'a>(
    receipts: &'a [Receipt],
    needle: Option<&str>,
) -> impl Iterator<Item = ItemMatch<'a>> + 'a {
    let needle = needle.map(str::to_lowercase);
    receipts
        .iter()
        .flat_map(|receipt| receipt.items.iter().map(move |item| ItemMatch { receipt, item }))
        .filter(move |line| match needle.as_deref() {
            Some(needle) => line.item.name.to_lowercase().contains(needle),
            None => true,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::models::{Account, Receipt, ReceiptItem};

    fn make_expense(
        date: &str,
        category: &str,
        account: Account,
        amount: Decimal,
        kind: TransactionKind,
    ) -> Expense {
        Expense {
            id: uuid::Uuid::new_v4(),
            user_id: uuid::Uuid::new_v4(),
            date: NaiveDate::parse_from_str(date, "%m/%d/%Y").unwrap(),
            account,
            category: category.into(),
            amount,
            kind,
            currency: "BYN".into(),
            amount_usd: None,
            description: String::new(),
        }
    }

    #[test]
    fn test_group_by_parse() {
        assert_eq!(GroupBy::parse("day"), Some(GroupBy::Day));
        assert_eq!(GroupBy::parse("week"), Some(GroupBy::Week));
        assert_eq!(GroupBy::parse("month"), Some(GroupBy::Month));
        assert_eq!(GroupBy::parse("year"), Some(GroupBy::Year));
        assert_eq!(GroupBy::parse("fortnight"), None);
        assert_eq!(GroupBy::parse("Day"), None);
    }

    #[test]
    fn test_summary() {
        let expenses = vec![
            make_expense("4/22/2026", "Food", Account::Cash, dec!(50.0), TransactionKind::Expense),
            make_expense(
                "4/22/2026",
                "Deposits",
                Account::Cash,
                dec!(100.0),
                TransactionKind::Income,
            ),
            make_expense(
                "4/23/2026",
                "Food",
                Account::PaymentCard,
                dec!(30.0),
                TransactionKind::Expense,
            ),
        ];
        let result = summary(&expenses, AmountKind::Native);
        assert_eq!(result.total_income, dec!(100));
        assert_eq!(result.total_expense, dec!(80));
        assert_eq!(result.net, dec!(20));
    }

    #[test]
    fn test_summary_usd_skips_unconverted() {
        let mut income =
            make_expense("4/22/2026", "Deposits", Account::Cash, dec!(100.0), TransactionKind::Income);
        income.amount_usd = Some(dec!(35.42));
        let mut expense =
            make_expense("4/22/2026", "Food", Account::Cash, dec!(50.0), TransactionKind::Expense);
        expense.amount_usd = Some(dec!(17.71));
        let unconverted =
            make_expense("4/23/2026", "Food", Account::Cash, dec!(30.0), TransactionKind::Expense);

        let result = summary(&[income, expense, unconverted], AmountKind::Usd);
        assert_eq!(result.total_income, dec!(35.42));
        assert_eq!(result.total_expense, dec!(17.71));
        assert_eq!(result.net, dec!(17.71));
    }

    #[test]
    fn test_by_category() {
        let expenses = vec![
            make_expense("4/22/2026", "Food", Account::Cash, dec!(60.0), TransactionKind::Expense),
            make_expense("4/22/2026", "Food", Account::Cash, dec!(40.0), TransactionKind::Expense),
            make_expense(
                "4/22/2026",
                "Transport",
                Account::Cash,
                dec!(50.0),
                TransactionKind::Expense,
            ),
        ];
        let result = by_category(&expenses, AmountKind::Native);
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].category, "Food");
        assert_eq!(result[0].amount, dec!(100));
        assert_eq!(result[0].percentage, dec!(66.67));
        assert_eq!(result[1].category, "Transport");
        assert_eq!(result[1].percentage, dec!(33.33));
    }

    #[test]
    fn test_by_account() {
        let expenses = vec![
            make_expense("4/22/2026", "Food", Account::Cash, dec!(30.0), TransactionKind::Expense),
            make_expense(
                "4/22/2026",
                "Deposits",
                Account::Cash,
                dec!(50.0),
                TransactionKind::Income,
            ),
            make_expense(
                "4/22/2026",
                "Food",
                Account::PaymentCard,
                dec!(20.0),
                TransactionKind::Expense,
            ),
        ];
        let result = by_account(&expenses, AmountKind::Native);
        assert_eq!(result.len(), 2);
    }

    #[test]
    fn test_usd_aggregation_excludes_null_amounts() {
        let mut converted_food =
            make_expense("4/22/2026", "Food", Account::Cash, dec!(50.0), TransactionKind::Expense);
        converted_food.amount_usd = Some(dec!(10));
        let unconverted_food =
            make_expense("4/22/2026", "Food", Account::Cash, dec!(30.0), TransactionKind::Expense);
        let mut converted_transport =
            make_expense("4/23/2026", "Transport", Account::Cash, dec!(20.0), TransactionKind::Expense);
        converted_transport.amount_usd = Some(dec!(5));
        let solo_unconverted =
            make_expense("4/24/2026", "Food", Account::Cash, dec!(40.0), TransactionKind::Expense);
        let expenses = [converted_food, unconverted_food, converted_transport, solo_unconverted];

        let totals = summary(&expenses, AmountKind::Usd);
        assert_eq!(totals.total_expense, dec!(15));

        let categories = by_category(&expenses, AmountKind::Usd);
        assert_eq!(categories.len(), 2);
        assert_eq!(categories[0].category, "Food");
        assert_eq!(categories[0].amount, dec!(10));
        assert_eq!(categories[0].percentage, dec!(66.67));
        assert_eq!(categories[1].category, "Transport");
        assert_eq!(categories[1].amount, dec!(5));
        assert_eq!(categories[1].percentage, dec!(33.33));

        let accounts = by_account(&expenses, AmountKind::Usd);
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].expense, dec!(15));

        let points = timeline(&expenses, GroupBy::Day, AmountKind::Usd);
        assert_eq!(points.len(), 2);
        assert_eq!(points[0].period, "2026-04-22");
        assert_eq!(points[0].expense, dec!(10));
        assert_eq!(points[1].period, "2026-04-23");
        assert_eq!(points[1].expense, dec!(5));
    }

    #[test]
    fn test_timeline_day() {
        let expenses = vec![
            make_expense("4/22/2026", "Food", Account::Cash, dec!(30.0), TransactionKind::Expense),
            make_expense(
                "4/22/2026",
                "Deposits",
                Account::Cash,
                dec!(50.0),
                TransactionKind::Income,
            ),
            make_expense("4/23/2026", "Food", Account::Cash, dec!(20.0), TransactionKind::Expense),
        ];
        let result = timeline(&expenses, GroupBy::Day, AmountKind::Native);
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].period, "2026-04-22");
    }

    #[test]
    fn test_timeline_month_and_year_keys() {
        let expenses = vec![
            make_expense("4/22/2026", "Food", Account::Cash, dec!(30.0), TransactionKind::Expense),
            make_expense("4/30/2026", "Food", Account::Cash, dec!(20.0), TransactionKind::Expense),
            make_expense("5/1/2026", "Food", Account::Cash, dec!(10.0), TransactionKind::Expense),
        ];
        let months = timeline(&expenses, GroupBy::Month, AmountKind::Native);
        assert_eq!(months.len(), 2);
        assert_eq!(months[0].period, "2026-04");
        assert_eq!(months[0].expense, dec!(50));
        assert_eq!(months[1].period, "2026-05");
        assert_eq!(months[1].expense, dec!(10));

        let years = timeline(&expenses, GroupBy::Year, AmountKind::Native);
        assert_eq!(years.len(), 1);
        assert_eq!(years[0].period, "2026");
        assert_eq!(years[0].expense, dec!(60));
    }

    #[test]
    fn test_timeline_week_keys() {
        let expenses = vec![
            make_expense("4/22/2026", "Food", Account::Cash, dec!(30.0), TransactionKind::Expense),
            make_expense("4/30/2026", "Food", Account::Cash, dec!(20.0), TransactionKind::Expense),
            make_expense("5/1/2026", "Food", Account::Cash, dec!(10.0), TransactionKind::Expense),
        ];
        let result = timeline(&expenses, GroupBy::Week, AmountKind::Native);
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].period, "2026-04-20 - 2026-04-26");
        assert_eq!(result[0].expense, dec!(30));
        assert_eq!(result[1].period, "2026-04-27 - 2026-05-03");
        assert_eq!(result[1].expense, dec!(30));
    }

    #[test]
    fn test_timeline_pads_short_years_for_sort() {
        let mut year999 = make_expense("4/22/2026", "Food", Account::Cash, dec!(30.0), TransactionKind::Expense);
        year999.date = NaiveDate::from_ymd_opt(999, 4, 22).unwrap();
        let mut year1000 =
            make_expense("4/22/2026", "Food", Account::Cash, dec!(10.0), TransactionKind::Expense);
        year1000.date = NaiveDate::from_ymd_opt(1000, 4, 22).unwrap();

        let expenses = [year999, year1000];

        let years = timeline(&expenses, GroupBy::Year, AmountKind::Native);
        assert_eq!(years.len(), 2);
        assert_eq!(years[0].period, "0999");
        assert_eq!(years[1].period, "1000");

        let months = timeline(&expenses, GroupBy::Month, AmountKind::Native);
        assert_eq!(months[0].period, "0999-04");
        assert_eq!(months[1].period, "1000-04");
    }

    fn date(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn test_period_bounds_current() {
        let today = date("2026-12-14");
        assert_eq!(
            period_bounds(GroupBy::Day, false, today).unwrap(),
            (date("2026-12-14"), date("2026-12-14"))
        );
        assert_eq!(
            period_bounds(GroupBy::Week, false, today).unwrap(),
            (date("2026-12-14"), date("2026-12-20"))
        );
        assert_eq!(
            period_bounds(GroupBy::Month, false, today).unwrap(),
            (date("2026-12-01"), date("2026-12-31"))
        );
        assert_eq!(
            period_bounds(GroupBy::Year, false, today).unwrap(),
            (date("2026-01-01"), date("2026-12-31"))
        );
    }

    #[test]
    fn test_period_bounds_last() {
        let today = date("2026-12-14");
        assert_eq!(
            period_bounds(GroupBy::Day, true, today).unwrap(),
            (date("2026-12-13"), date("2026-12-13"))
        );
        assert_eq!(
            period_bounds(GroupBy::Week, true, today).unwrap(),
            (date("2026-12-07"), date("2026-12-13"))
        );
        assert_eq!(
            period_bounds(GroupBy::Month, true, today).unwrap(),
            (date("2026-11-01"), date("2026-11-30"))
        );
        assert_eq!(
            period_bounds(GroupBy::Year, true, today).unwrap(),
            (date("2025-01-01"), date("2025-12-31"))
        );
    }

    #[test]
    fn test_period_bounds_week_on_sunday() {
        let today = date("2026-12-13");
        assert_eq!(
            period_bounds(GroupBy::Week, false, today).unwrap(),
            (date("2026-12-07"), date("2026-12-13"))
        );
        assert_eq!(
            period_bounds(GroupBy::Week, true, today).unwrap(),
            (date("2026-11-30"), date("2026-12-06"))
        );
    }

    #[test]
    fn test_period_bounds_year_boundary() {
        let today = date("2026-01-01");
        assert_eq!(
            period_bounds(GroupBy::Day, true, today).unwrap(),
            (date("2025-12-31"), date("2025-12-31"))
        );
        assert_eq!(
            period_bounds(GroupBy::Week, false, today).unwrap(),
            (date("2025-12-29"), date("2026-01-04"))
        );
        assert_eq!(
            period_bounds(GroupBy::Week, true, today).unwrap(),
            (date("2025-12-22"), date("2025-12-28"))
        );
        assert_eq!(
            period_bounds(GroupBy::Month, true, today).unwrap(),
            (date("2025-12-01"), date("2025-12-31"))
        );
        assert_eq!(
            period_bounds(GroupBy::Year, true, today).unwrap(),
            (date("2025-01-01"), date("2025-12-31"))
        );
    }

    #[test]
    fn test_period_bounds_february() {
        assert_eq!(
            period_bounds(GroupBy::Month, false, date("2024-02-29")).unwrap(),
            (date("2024-02-01"), date("2024-02-29"))
        );
        assert_eq!(
            period_bounds(GroupBy::Month, true, date("2024-03-31")).unwrap(),
            (date("2024-02-01"), date("2024-02-29"))
        );
        assert_eq!(
            period_bounds(GroupBy::Month, false, date("2026-02-10")).unwrap(),
            (date("2026-02-01"), date("2026-02-28"))
        );
    }

    fn item(
        name: &str,
        unit_price: Decimal,
        quantity: Decimal,
        total: Decimal,
    ) -> ReceiptItem {
        ReceiptItem {
            receipt_id: uuid::Uuid::new_v4(),
            position: 0,
            code: String::new(),
            name: name.into(),
            unit_price,
            quantity,
            discount: Decimal::ZERO,
            total,
        }
    }

    fn receipt(day: &str, total: Decimal, attached: bool, items: Vec<ReceiptItem>) -> Receipt {
        Receipt {
            id: uuid::Uuid::new_v4(),
            user_id: uuid::Uuid::new_v4(),
            expense_id: attached.then(uuid::Uuid::new_v4),
            date: date(day),
            total,
            currency: "BYN".into(),
            account: Account::Cash,
            fiscal_id: String::new(),
            items,
        }
    }

    #[test]
    fn test_journal_groups_days_and_counts_pending() {
        let receipts = [
            receipt("2026-12-13", dec!(10.94), true, vec![item("П/Ф ЦЫПЛ.", dec!(16.99), dec!(0.644), dec!(10.94))]),
            receipt("2026-12-14", dec!(4.23), true, vec![item("Яблоко", dec!(1.16), dec!(1.072), dec!(1.24)), item("Риет", dec!(2.99), dec!(1), dec!(2.99))]),
            receipt("2026-12-14", dec!(1.39), false, vec![item("ХЛЕБЦЫ", dec!(1.39), dec!(1.000), dec!(1.39))]),
        ];
        let result = journal(&receipts);
        assert_eq!(result.days.iter().map(|d| d.date).collect::<Vec<_>>(), [date("2026-12-13"), date("2026-12-14")]);
        assert_eq!(result.days[0].receipts.len(), 1);
        assert_eq!(result.days[0].total, dec!(10.94));
        assert_eq!(result.days[1].receipts.len(), 2);
        assert_eq!(result.days[1].total, dec!(5.62));
        assert_eq!((result.receipts, result.items), (3, 4));
        assert_eq!(result.total, dec!(16.56));
        assert_eq!((result.pending, result.pending_total), (1, dec!(1.39)));
    }

    #[test]
    fn test_journal_is_empty_without_receipts() {
        let result = journal(&[]);
        assert!(result.days.is_empty());
        assert_eq!(result.total, Decimal::ZERO);
    }

    #[test]
    fn test_find_items_matches_case_insensitively() {
        let receipts = [receipt("2026-12-14", dec!(4), true, vec![
            item("МОЛОКО ДЕТ.ДЕПИ 3.2% 250МЛ", dec!(0.82), dec!(1.000), dec!(0.82)),
            item("Молоко Пит. 1Л", dec!(2.98), dec!(1.000), dec!(2.98)),
            item("ХЛЕБЦЫ", dec!(1.39), dec!(1.000), dec!(1.39)),
        ])];
        let result = find_items(&receipts, "молОко");
        assert_eq!(result.lines.len(), 2);
        assert_eq!(result.lines[0].item.name, "МОЛОКО ДЕТ.ДЕПИ 3.2% 250МЛ");
        assert_eq!(result.lines[0].receipt.id, receipts[0].id);
        assert_eq!(result.total, dec!(3.80));
        assert!(find_items(&receipts, "zzz").lines.is_empty());
        assert_eq!(find_items(&receipts, "zzz").total, Decimal::ZERO);
    }

    #[test]
    fn test_top_products_merges_names_ignoring_case() {
        let receipts = [
            receipt("2026-12-01", dec!(1), true, vec![item("МОЛОКО 1Л", dec!(1), dec!(1.000), dec!(1))]),
            receipt("2026-12-02", dec!(1), true, vec![item("молоко 1л", dec!(1), dec!(1.000), dec!(1))]),
            receipt("2026-12-03", dec!(1), false, vec![item("Молоко 1Л", dec!(1), dec!(1.000), dec!(1))]),
        ];
        let result = top_products(&receipts, None, 10);
        assert_eq!(result.products.len(), 1);
        assert_eq!(result.products[0].name, "МОЛОКО 1Л");
        assert_eq!(result.products[0].quantity, dec!(3));
        assert_eq!(result.products[0].purchases, 3);
        assert_eq!(result.products[0].amount, dec!(3));
        assert_eq!(result.products[0].share, dec!(100));
        assert_eq!((result.total_products, result.total_amount), (1, dec!(3)));
    }

    #[test]
    fn test_top_products_counts_distinct_receipts() {
        let receipts = [receipt("2026-12-14", dec!(1.64), true, vec![
            item("МОЛОКО", dec!(0.82), dec!(1.000), dec!(0.82)),
            item("МОЛОКО", dec!(0.82), dec!(1.000), dec!(0.82)),
        ])];
        let result = top_products(&receipts, None, 10);
        assert_eq!((result.products[0].quantity, result.products[0].purchases), (dec!(2), 1));
    }

    #[test]
    fn test_top_products_limit_share_and_totals() {
        let receipts = [receipt("2026-12-14", dec!(22.40), true, vec![
            item("Г", dec!(10.94), dec!(1.000), dec!(10.94)),
            item("А", dec!(2.98), dec!(1.000), dec!(2.98)),
            item("В", dec!(4.99), dec!(1.000), dec!(4.99)),
            item("Б", dec!(3.49), dec!(1.000), dec!(3.49)),
        ])];
        let result = top_products(&receipts, None, 3);
        assert_eq!(result.products.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Г", "В", "Б"]);
        assert_eq!(result.products.iter().map(|p| p.share).collect::<Vec<_>>(), [dec!(48.8), dec!(22.3), dec!(15.6)]);
        assert_eq!((result.total_products, result.shown_amount, result.total_amount), (4, dec!(19.42), dec!(22.40)));
    }

    #[test]
    fn test_top_products_ties_sort_by_name_and_needle_filters() {
        let receipts = [receipt("2026-12-14", dec!(2), true, vec![item("Б", dec!(1), dec!(1), dec!(1)), item("А", dec!(1), dec!(1), dec!(1))])];
        assert_eq!(top_products(&receipts, None, 10).products.len(), 2);
        assert_eq!(top_products(&receipts, None, 10).products[0].name, "А");
        let filtered = top_products(&receipts, Some("а"), 10);
        assert_eq!(filtered.products[0].name, "А");
        assert_eq!(filtered.products[0].share, dec!(100));
        assert_eq!((filtered.total_products, filtered.total_amount, filtered.shown_amount), (1, dec!(1), dec!(1)));
        assert!(top_products(&receipts, Some("zzz"), 10).products.is_empty());
    }

    #[test]
    fn test_top_products_without_lines_has_zero_share_total() {
        let result = top_products(&[], None, 10);
        assert!(result.products.is_empty());
        assert_eq!((result.total_products, result.total_amount), (0, Decimal::ZERO));
    }
}
