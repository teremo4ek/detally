use std::collections::HashMap;

use axum::extract::Multipart;
use chrono::NaiveDate;
use csv::{ReaderBuilder, StringRecord};
use rust_decimal::Decimal;
use uuid::Uuid;

use crate::common::error::{AppError, AppResult};
use crate::common::models::dto::{ExpensesQuery, UpdateExpenseRequest};
use crate::common::models::receipt::ReceiptReport;
use crate::common::models::{Account, Expense, TransactionKind};
use crate::common::state::AppState;

use super::usd_conversion::{convert_to_usd, ConversionReport};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub imported: usize,
    pub duplicates: usize,
    pub receipts_attached: usize,
}

#[derive(Debug, PartialEq)]
pub enum UploadOutcome {
    Csv(ImportReport),
    Receipt(ReceiptReport),
}

#[derive(Debug, PartialEq, Eq, Hash)]
struct DedupKey {
    date: NaiveDate,
    account: String,
    category: String,
    amount: Decimal,
    kind: TransactionKind,
    currency: String,
}

pub async fn upload(
    state: &AppState,
    user_id: Uuid,
    mut multipart: Multipart,
) -> AppResult<(UploadOutcome, ConversionReport)> {
    while let Some(field) = multipart.next_field().await? {
        let name = field.name().unwrap_or_default().to_string();
        if name != "file" {
            continue;
        }

        let data = field.bytes().await?;
        return import_bytes(state, user_id, &data).await;
    }

    Err(AppError::BadRequest("no 'file' field in upload".into()))
}

pub async fn import_bytes(
    state: &AppState,
    user_id: Uuid,
    data: &[u8],
) -> AppResult<(UploadOutcome, ConversionReport)> {
    import_bytes_with(state, user_id, data, super::receipt_service::extract_image_text).await
}

async fn import_bytes_with(
    state: &AppState,
    user_id: Uuid,
    data: &[u8],
    ocr: impl Fn(&[u8]) -> AppResult<String>,
) -> AppResult<(UploadOutcome, ConversionReport)> {
    let outcome = if data.starts_with(b"%PDF-") {
        let report = super::receipt_service::import_receipt(state, user_id, data).await?;
        UploadOutcome::Receipt(report)
    } else if super::receipt_service::looks_like_image(data) {
        // before the HTML check: looks_like_html scans the whole payload for <pre
        let text = ocr(data)?;
        let report = super::receipt_service::import_receipt_text(state, user_id, &text).await?;
        UploadOutcome::Receipt(report)
    } else if super::receipt_service::looks_like_html(data) {
        let html = std::str::from_utf8(data)
            .map_err(|_| AppError::BadRequest("HTML receipt must be UTF-8".into()))?;
        let report = super::receipt_service::import_html(state, user_id, html).await?;
        UploadOutcome::Receipt(report)
    } else {
        let content = String::from_utf8(data.to_vec())
            .map_err(|_| AppError::BadRequest("CSV file must be UTF-8".into()))?;
        let report = import_csv(state, user_id, &content).await?;
        UploadOutcome::Csv(report)
    };
    let conversion = super::usd_conversion::convert_to_usd(state, user_id).await?;
    Ok((outcome, conversion))
}

pub async fn import_url(
    state: &AppState,
    user_id: Uuid,
    url: &str,
) -> AppResult<(UploadOutcome, ConversionReport)> {
    let data = crate::common::helpers::http::fetch_bytes(url).await?;
    import_bytes(state, user_id, &data).await
}

pub async fn import_csv(
    state: &AppState,
    user_id: Uuid,
    content: &str,
) -> AppResult<ImportReport> {
    let expenses = parse_csv(content, user_id)?;
    if expenses.is_empty() {
        return Ok(ImportReport::default());
    }
    let min_date = expenses.iter().map(|e| e.date).min().unwrap();
    let max_date = expenses.iter().map(|e| e.date).max().unwrap();
    let mut report = ImportReport::default();

    let mut tx = state.pool.begin().await?;
    let existing = sqlx::query_as::<_, (NaiveDate, String, String, String, String, String)>(
        "SELECT date, account, category, amount, kind, currency FROM expenses
         WHERE user_id = ? AND date BETWEEN ? AND ?",
    )
    .bind(user_id.to_string())
    .bind(min_date)
    .bind(max_date)
    .fetch_all(&mut *tx)
    .await?;

    let mut counts: HashMap<DedupKey, usize> = HashMap::new();
    for (date, account, category, amount, kind, currency) in existing {
        let amount: Decimal = amount
            .parse()
            .map_err(|_| AppError::Database("invalid amount stored in expenses".into()))?;
        let kind: TransactionKind = kind
            .parse()
            .map_err(|_| AppError::Database("invalid kind stored in expenses".into()))?;
        *counts
            .entry(DedupKey {
                date,
                account,
                category,
                amount,
                kind,
                currency,
            })
            .or_insert(0) += 1;
    }

    for expense in &expenses {
        let key = DedupKey {
            date: expense.date,
            account: expense.account.to_string(),
            category: expense.category.clone(),
            amount: expense.amount,
            kind: expense.kind,
            currency: expense.currency.clone(),
        };
        if let Some(n) = counts.get_mut(&key)
            && *n > 0
        {
            *n -= 1;
            report.duplicates += 1;
            continue;
        }

        insert_expense(&mut tx, expense).await?;
        report.imported += 1;
    }
    report.receipts_attached =
        super::receipt_service::attach_pending_receipts(&mut tx, user_id).await?;
    tx.commit().await?;

    Ok(report)
}

pub(crate) async fn insert_expense(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    expense: &Expense,
) -> AppResult<()> {
    sqlx::query(
        "INSERT INTO expenses (id, user_id, date, account, category, amount, kind, currency, description)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(expense.id.to_string())
    .bind(expense.user_id.to_string())
    .bind(expense.date)
    .bind(expense.account.to_string())
    .bind(expense.category.clone())
    .bind(expense.amount.to_string())
    .bind(expense.kind.to_string())
    .bind(expense.currency.clone())
    .bind(expense.description.clone())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub fn parse_csv(content: &str, user_id: Uuid) -> AppResult<Vec<Expense>> {
    let mut reader = ReaderBuilder::new()
        .flexible(true)
        .from_reader(content.as_bytes());

    let headers = reader.headers()?.clone();
    validate_headers(&headers)?;

    let mut expenses = Vec::new();
    for result in reader.records() {
        let record = result?;
        if record.is_empty() || record.get(0).is_none_or(|d| d.is_empty()) {
            continue;
        }
        let expense = parse_record(&record, user_id)?;
        expenses.push(expense);
    }

    Ok(expenses)
}

fn validate_headers(headers: &csv::StringRecord) -> AppResult<()> {
    if headers.len() < 8 {
        return Err(AppError::BadRequest(format!(
            "expected at least 8 columns, got {}",
            headers.len()
        )));
    }
    Ok(())
}

fn parse_record(record: &StringRecord, user_id: Uuid) -> AppResult<Expense> {
    let date_str = record.get(0).unwrap_or_default();
    if date_str.is_empty() {
        return Err(AppError::BadRequest("empty date field".into()));
    }

    let date = NaiveDate::parse_from_str(date_str, "%m/%d/%Y")
        .map_err(|e| format!("invalid date '{}': {}", date_str, e))?;

    let account: Account = record
        .get(1)
        .unwrap_or_default()
        .parse()
        .map_err(|e: String| AppError::BadRequest(e))?;

    let category = record.get(2).unwrap_or_default().trim().to_string();
    if category.is_empty() {
        return Err(AppError::BadRequest("empty category field".into()));
    }

    let parsed: Decimal = record
        .get(3)
        .unwrap_or_default()
        .parse()
        .map_err(|e| format!("invalid amount: {}", e))?;
    let kind = if parsed < Decimal::ZERO {
        TransactionKind::Expense
    } else {
        TransactionKind::Income
    };
    let amount = parsed.abs();

    let currency = record.get(4).unwrap_or_default().trim().to_uppercase();
    let description = record.get(7).unwrap_or_default().trim().to_string();

    Ok(Expense {
        id: Uuid::new_v4(),
        user_id,
        date,
        account,
        category,
        amount,
        kind,
        currency,
        amount_usd: None,
        description,
    })
}

#[derive(Debug, sqlx::FromRow)]
struct ExpenseRow {
    id: String,
    user_id: String,
    date: NaiveDate,
    account: String,
    category: String,
    amount: String,
    kind: String,
    currency: String,
    amount_usd: Option<String>,
    description: String,
}

impl ExpenseRow {
    fn into_expense(self) -> AppResult<Expense> {
        Ok(Expense {
            id: self
                .id
                .parse()
                .map_err(|_| AppError::Database("invalid expense id stored in expenses".into()))?,
            user_id: self
                .user_id
                .parse()
                .map_err(|_| AppError::Database("invalid user id stored in expenses".into()))?,
            date: self.date,
            account: self
                .account
                .parse()
                .map_err(|_| AppError::Database("invalid account stored in expenses".into()))?,
            category: self.category,
            amount: self
                .amount
                .parse()
                .map_err(|_| AppError::Database("invalid amount stored in expenses".into()))?,
            kind: self
                .kind
                .parse()
                .map_err(|_| AppError::Database("invalid kind stored in expenses".into()))?,
            currency: self.currency,
            amount_usd: self
                .amount_usd
                .map(|v| v.parse::<Decimal>())
                .transpose()
                .map_err(|_| AppError::Database("invalid amount_usd stored in expenses".into()))?,
            description: self.description,
        })
    }
}

const EXPENSE_COLUMNS: &str =
    "id, user_id, date, account, category, amount, kind, currency, amount_usd, description";

fn push_filters<'a>(
    qb: &mut sqlx::QueryBuilder<'a, sqlx::Sqlite>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    category: Option<&'a str>,
    account: Option<&'a str>,
) {
    if let Some(from) = from {
        qb.push(" AND date >= ").push_bind(from);
    }
    if let Some(to) = to {
        qb.push(" AND date <= ").push_bind(to);
    }
    if let Some(category) = category.filter(|c| !c.is_empty()) {
        qb.push(" AND category = ").push_bind(category);
    }
    if let Some(account) = account.filter(|a| !a.is_empty()) {
        qb.push(" AND account = ").push_bind(account);
    }
}

fn search_needle(description: Option<&str>) -> Option<String> {
    description
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_lowercase)
}

fn description_matches(description: &str, needle: &str) -> bool {
    description.to_lowercase().contains(needle)
}

async fn fetch_all_expenses(
    state: &AppState,
    user_id: Uuid,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    category: Option<&str>,
    account: Option<&str>,
) -> AppResult<Vec<Expense>> {
    let mut qb = sqlx::QueryBuilder::new(format!(
        "SELECT {EXPENSE_COLUMNS} FROM expenses WHERE user_id = "
    ));
    qb.push_bind(user_id.to_string());
    push_filters(&mut qb, from, to, category, account);
    qb.push(" ORDER BY date DESC, rowid DESC");

    let rows: Vec<ExpenseRow> = qb.build_query_as().fetch_all(&state.pool).await?;
    rows.into_iter().map(ExpenseRow::into_expense).collect()
}

pub async fn list_expenses(
    state: &AppState,
    user_id: Uuid,
    query: &ExpensesQuery,
) -> AppResult<Vec<Expense>> {
    let page = query.page.unwrap_or(1).max(1);
    let per_page = query.per_page.unwrap_or(50).min(100);

    if let Some(needle) = search_needle(query.description.as_deref()) {
        let offset = (page - 1) as usize * per_page as usize;
        let all = fetch_all_expenses(
            state,
            user_id,
            query.from,
            query.to,
            query.category.as_deref(),
            query.account.as_deref(),
        )
        .await?;
        return Ok(all
            .into_iter()
            .filter(|e| description_matches(&e.description, &needle))
            .skip(offset)
            .take(per_page as usize)
            .collect());
    }

    let offset = (page - 1) as i64 * per_page as i64;
    let mut qb = sqlx::QueryBuilder::new(format!(
        "SELECT {EXPENSE_COLUMNS} FROM expenses WHERE user_id = "
    ));
    qb.push_bind(user_id.to_string());
    push_filters(
        &mut qb,
        query.from,
        query.to,
        query.category.as_deref(),
        query.account.as_deref(),
    );
    qb.push(" ORDER BY date DESC, rowid DESC LIMIT ")
        .push_bind(per_page as i64)
        .push(" OFFSET ")
        .push_bind(offset);

    let rows: Vec<ExpenseRow> = qb.build_query_as().fetch_all(&state.pool).await?;
    rows.into_iter().map(ExpenseRow::into_expense).collect()
}

pub async fn count_expenses(
    state: &AppState,
    user_id: Uuid,
    query: &ExpensesQuery,
) -> AppResult<usize> {
    if let Some(needle) = search_needle(query.description.as_deref()) {
        let all = fetch_all_expenses(
            state,
            user_id,
            query.from,
            query.to,
            query.category.as_deref(),
            query.account.as_deref(),
        )
        .await?;
        return Ok(all
            .iter()
            .filter(|e| description_matches(&e.description, &needle))
            .count());
    }

    let mut qb = sqlx::QueryBuilder::new("SELECT COUNT(*) FROM expenses WHERE user_id = ");
    qb.push_bind(user_id.to_string());
    push_filters(
        &mut qb,
        query.from,
        query.to,
        query.category.as_deref(),
        query.account.as_deref(),
    );

    let count: i64 = qb.build_query_scalar().fetch_one(&state.pool).await?;
    Ok(count as usize)
}

pub async fn delete_expense(state: &AppState, user_id: Uuid, expense_id: Uuid) -> AppResult<()> {
    let result = sqlx::query("DELETE FROM expenses WHERE id = ? AND user_id = ?")
        .bind(expense_id.to_string())
        .bind(user_id.to_string())
        .execute(&state.pool)
        .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound("expense not found".into()));
    }
    Ok(())
}

pub async fn get_expense(
    state: &AppState,
    user_id: Uuid,
    expense_id: Uuid,
) -> AppResult<Expense> {
    let row: Option<ExpenseRow> = sqlx::query_as(&format!(
        "SELECT {EXPENSE_COLUMNS} FROM expenses WHERE id = ? AND user_id = ?"
    ))
    .bind(expense_id.to_string())
    .bind(user_id.to_string())
    .fetch_optional(&state.pool)
    .await?;

    row.map(ExpenseRow::into_expense)
        .transpose()?
        .ok_or_else(|| AppError::NotFound("expense not found".into()))
}

pub async fn update_expense(
    state: &AppState,
    user_id: Uuid,
    expense_id: Uuid,
    req: UpdateExpenseRequest,
) -> AppResult<Expense> {
    if req.amount <= Decimal::ZERO {
        return Err(AppError::BadRequest("amount must be positive".into()));
    }
    let currency = req.currency.trim().to_uppercase();
    if currency.is_empty() {
        return Err(AppError::BadRequest("currency must not be empty".into()));
    }

    let result = sqlx::query(
        "UPDATE expenses
         SET date = ?, account = ?, category = ?, amount = ?, kind = ?, currency = ?,
             description = ?, amount_usd = NULL
         WHERE id = ? AND user_id = ?",
    )
    .bind(req.date)
    .bind(req.account.to_string())
    .bind(req.category)
    .bind(req.amount.to_string())
    .bind(req.kind.to_string())
    .bind(&currency)
    .bind(req.description)
    .bind(expense_id.to_string())
    .bind(user_id.to_string())
    .execute(&state.pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound("expense not found".into()));
    }

    let _ = convert_to_usd(state, user_id).await;
    get_expense(state, user_id, expense_id).await
}

pub async fn list_unconverted(state: &AppState, user_id: Uuid) -> AppResult<Vec<Expense>> {
    let rows: Vec<ExpenseRow> = sqlx::query_as(&format!(
        "SELECT {EXPENSE_COLUMNS} FROM expenses
         WHERE user_id = ? AND amount_usd IS NULL
         ORDER BY date, rowid"
    ))
    .bind(user_id.to_string())
    .fetch_all(&state.pool)
    .await?;
    rows.into_iter().map(ExpenseRow::into_expense).collect()
}

pub async fn get_user_expenses(
    state: &AppState,
    user_id: Uuid,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    description: Option<&str>,
) -> AppResult<Vec<Expense>> {
    let mut qb = sqlx::QueryBuilder::new(format!(
        "SELECT {EXPENSE_COLUMNS} FROM expenses WHERE user_id = "
    ));
    qb.push_bind(user_id.to_string());
    push_filters(&mut qb, from, to, None, None);
    qb.push(" ORDER BY rowid");

    let rows: Vec<ExpenseRow> = qb.build_query_as().fetch_all(&state.pool).await?;
    let mut expenses: Vec<Expense> = rows
        .into_iter()
        .map(ExpenseRow::into_expense)
        .collect::<AppResult<Vec<_>>>()?;
    if let Some(needle) = search_needle(description) {
        expenses.retain(|e| description_matches(&e.description, &needle));
    }
    Ok(expenses)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::config::Config;
    use crate::common::models::ReceiptStatus;
    use crate::common::services::auth_service;
    use rust_decimal::dec;

    const VALID_CSV: &str = "\
date,account,category,amount,currency,converted amount,currency,description
4/22/2026,Cash,Food,-17.26,BYN,-17.26,BYN,Сухофрукты
4/22/2026,Cash,Food,-15.31,BYN,-15.31,BYN,Евроопт
4/22/2026,Cash,Deposits,100,BYN,100,BYN,";

    #[test]
    fn test_parse_valid_csv() {
        let user_id = Uuid::new_v4();
        let expenses = parse_csv(VALID_CSV, user_id).unwrap();
        assert_eq!(expenses.len(), 3);
        assert_eq!(expenses[0].category, "Food");
        assert_eq!(expenses[0].amount, dec!(17.26));
        assert_eq!(expenses[0].kind, TransactionKind::Expense);
        assert_eq!(expenses[2].category, "Deposits");
        assert_eq!(expenses[2].amount, dec!(100));
        assert_eq!(expenses[2].kind, TransactionKind::Income);
    }

    #[test]
    fn test_parse_skips_empty_rows() {
        let csv = "\
date,account,category,amount,currency,converted amount,currency,description
4/22/2026,Cash,Food,-10,BYN,-10,BYN,Test
,,,,,,
";
        let expenses = parse_csv(csv, Uuid::new_v4()).unwrap();
        assert_eq!(expenses.len(), 1);
    }

    #[test]
    fn test_parse_invalid_date() {
        let csv = "\
date,account,category,amount,currency,converted amount,currency,description
not-a-date,Cash,Food,-10,BYN,-10,BYN,Test
";
        let result = parse_csv(csv, Uuid::new_v4());
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_accepts_custom_category() {
        let csv = "\
date,account,category,amount,currency,converted amount,currency,description
4/22/2026,Cash,Eating out,-10,BYN,-10,BYN,Test
";
        let expenses = parse_csv(csv, Uuid::new_v4()).unwrap();
        assert_eq!(expenses.len(), 1);
        assert_eq!(expenses[0].category, "Eating out");
    }

    #[test]
    fn test_parse_rejects_empty_category() {
        let csv = "\
date,account,category,amount,currency,converted amount,currency,description
4/22/2026,Cash,,-10,BYN,-10,BYN,Test
";
        let result = parse_csv(csv, Uuid::new_v4());
        assert!(matches!(result, Err(AppError::BadRequest(_))));
    }

    #[test]
    fn test_parse_normalizes_currency_case() {
        let csv = "\
date,account,category,amount,currency,converted amount,currency,description
4/22/2026,Cash,Food,-10,byn,-10,byn,Test
";
        let expenses = parse_csv(csv, Uuid::new_v4()).unwrap();
        assert_eq!(expenses[0].currency, "BYN");
    }

    async fn test_state() -> AppState {
        let config = Config {
            jwt_secret: "test_secret".into(),
            jwt_expires_in: 3600,
            port: 0,
            database_url: "sqlite::memory:".into(),
        };
        AppState::from_config(&config).await.unwrap()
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

    fn empty_query() -> ExpensesQuery {
        ExpensesQuery {
            from: None,
            to: None,
            category: None,
            account: None,
            description: None,
            page: None,
            per_page: None,
        }
    }

    #[tokio::test]
    async fn test_import_csv_inserts_rows() {
        let (state, user_id) = registered_state().await;
        let report = import_csv(&state, user_id, VALID_CSV).await.unwrap();
        assert_eq!(
            report,
            ImportReport {
                imported: 3,
                duplicates: 0,
                receipts_attached: 0
            }
        );
        assert_eq!(
            count_expenses(&state, user_id, &empty_query()).await.unwrap(),
            3
        );
        let expenses = list_expenses(&state, user_id, &empty_query()).await.unwrap();
        assert!(expenses.iter().all(|e| e.amount_usd.is_none()));
    }

    #[tokio::test]
    async fn test_description_filter_cyrillic_case_insensitive() {
        let (state, user_id) = registered_state().await;
        import_csv(&state, user_id, VALID_CSV).await.unwrap();
        let mut query = empty_query();
        query.description = Some("сухофрукты".into());
        assert_eq!(
            count_expenses(&state, user_id, &query).await.unwrap(),
            1
        );
        let expenses = list_expenses(&state, user_id, &query).await.unwrap();
        assert_eq!(expenses.len(), 1);
        assert_eq!(expenses[0].description, "Сухофрукты");
    }

    #[tokio::test]
    async fn test_description_filter_paginates_in_rust() {
        let (state, user_id) = registered_state().await;
        let seed = "\
date,account,category,amount,currency,converted amount,currency,description
4/22/2026,Cash,Food,-10,BYN,-10,BYN,Coffee shop
4/21/2026,Cash,Food,-5,BYN,-5,BYN,Metro
4/20/2026,Cash,Food,-7,BYN,-7,BYN,coffee to go
";
        import_csv(&state, user_id, seed).await.unwrap();
        let mut query = empty_query();
        query.description = Some("COFFEE".into());
        query.page = Some(2);
        query.per_page = Some(1);
        assert_eq!(count_expenses(&state, user_id, &query).await.unwrap(), 2);
        let expenses = list_expenses(&state, user_id, &query).await.unwrap();
        assert_eq!(expenses.len(), 1);
        assert!(expenses[0].description.to_lowercase().contains("coffee"));
    }

    #[tokio::test]
    async fn test_import_csv_same_file_twice_skips_all() {
        let (state, user_id) = registered_state().await;
        import_csv(&state, user_id, VALID_CSV).await.unwrap();
        let report = import_csv(&state, user_id, VALID_CSV).await.unwrap();
        assert_eq!(
            report,
            ImportReport {
                imported: 0,
                duplicates: 3,
                receipts_attached: 0
            }
        );
        assert_eq!(
            count_expenses(&state, user_id, &empty_query()).await.unwrap(),
            3
        );
    }

    #[tokio::test]
    async fn test_import_csv_preserves_existing_description() {
        let (state, user_id) = registered_state().await;
        let seed = "\
date,account,category,amount,currency,converted amount,currency,description
4/22/2026,Cash,Food,-17.26,BYN,-17.26,BYN,Original
";
        import_csv(&state, user_id, seed).await.unwrap();
        let report = import_csv(&state, user_id, VALID_CSV).await.unwrap();
        assert_eq!(
            report,
            ImportReport {
                imported: 2,
                duplicates: 1,
                receipts_attached: 0
            }
        );
        let expenses = list_expenses(&state, user_id, &empty_query()).await.unwrap();
        let seeded = expenses
            .iter()
            .find(|e| e.amount == dec!(17.26))
            .unwrap();
        assert_eq!(seeded.description, "Original");
    }

    #[tokio::test]
    async fn test_import_csv_inserts_surplus_identical_rows() {
        let (state, user_id) = registered_state().await;
        let seed = "\
date,account,category,amount,currency,converted amount,currency,description
4/22/2026,Cash,Food,-2.2,BYN,-2.2,BYN,
";
        import_csv(&state, user_id, seed).await.unwrap();
        let two_identical = "\
date,account,category,amount,currency,converted amount,currency,description
4/22/2026,Cash,Food,-2.2,BYN,-2.2,BYN,
4/22/2026,Cash,Food,-2.2,BYN,-2.2,BYN,
";
        let report = import_csv(&state, user_id, two_identical)
            .await
            .unwrap();
        assert_eq!(
            report,
            ImportReport {
                imported: 1,
                duplicates: 1,
                receipts_attached: 0
            }
        );
        assert_eq!(
            count_expenses(&state, user_id, &empty_query()).await.unwrap(),
            2
        );
    }

    #[tokio::test]
    async fn test_import_csv_amount_scale_variant_is_duplicate() {
        let (state, user_id) = registered_state().await;
        sqlx::query(
            "INSERT INTO expenses (id, user_id, date, account, category, amount, kind, currency, description)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(user_id.to_string())
        .bind(NaiveDate::from_ymd_opt(2026, 4, 22).unwrap())
        .bind("Cash")
        .bind("Food")
        .bind("17.260")
        .bind("expense")
        .bind("BYN")
        .bind("")
        .execute(&state.pool)
        .await
        .unwrap();
        let report = import_csv(&state, user_id, VALID_CSV).await.unwrap();
        assert_eq!(
            report,
            ImportReport {
                imported: 2,
                duplicates: 1,
                receipts_attached: 0
            }
        );
    }

    #[tokio::test]
    async fn test_import_csv_income_does_not_dedup_against_expense() {
        let (state, user_id) = registered_state().await;
        sqlx::query(
            "INSERT INTO expenses (id, user_id, date, account, category, amount, kind, currency, description)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(user_id.to_string())
        .bind(NaiveDate::from_ymd_opt(2026, 4, 22).unwrap())
        .bind("Cash")
        .bind("Food")
        .bind("100")
        .bind("expense")
        .bind("BYN")
        .bind("")
        .execute(&state.pool)
        .await
        .unwrap();
        let csv = "\
date,account,category,amount,currency,converted amount,currency,description
4/22/2026,Cash,Food,100,BYN,100,BYN,Refund
";
        let report = import_csv(&state, user_id, csv).await.unwrap();
        assert_eq!(
            report,
            ImportReport {
                imported: 1,
                duplicates: 0,
                receipts_attached: 0
            }
        );
    }

    #[tokio::test]
    async fn test_import_csv_dedup_scoped_to_user() {
        let (state, user_id) = registered_state().await;
        let (_token, other) = auth_service::register(
            &state,
            "other@example.com".into(),
            "password123".into(),
            &state.jwt_secret,
            state.jwt_expires_in,
        )
        .await
        .unwrap();
        import_csv(&state, user_id, VALID_CSV).await.unwrap();
        let report = import_csv(&state, other.id, VALID_CSV).await.unwrap();
        assert_eq!(
            report,
            ImportReport {
                imported: 3,
                duplicates: 0,
                receipts_attached: 0
            }
        );
    }

    #[tokio::test]
    async fn test_import_csv_dedup_ignores_rows_outside_csv_date_range() {
        let (state, user_id) = registered_state().await;
        sqlx::query(
            "INSERT INTO expenses (id, user_id, date, account, category, amount, kind, currency, description)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(user_id.to_string())
        .bind(NaiveDate::from_ymd_opt(2026, 3, 1).unwrap())
        .bind("Cash")
        .bind("Food")
        .bind("17.26")
        .bind("expense")
        .bind("BYN")
        .bind("")
        .execute(&state.pool)
        .await
        .unwrap();
        let report = import_csv(&state, user_id, VALID_CSV).await.unwrap();
        assert_eq!(
            report,
            ImportReport {
                imported: 3,
                duplicates: 0,
                receipts_attached: 0
            }
        );
        let report = import_csv(&state, user_id, VALID_CSV).await.unwrap();
        assert_eq!(
            report,
            ImportReport {
                imported: 0,
                duplicates: 3,
                receipts_attached: 0
            }
        );
    }

    #[tokio::test]
    async fn test_update_expense_normalizes_currency_case() {
        let (state, user_id) = registered_state().await;
        crate::common::services::usd_conversion::seed_usd_rate(
            &state,
            NaiveDate::from_ymd_opt(2026, 4, 22).unwrap(),
            dec!(2.8230),
        )
        .await;
        import_csv(&state, user_id, VALID_CSV).await.unwrap();
        let expenses = list_expenses(&state, user_id, &empty_query()).await.unwrap();
        let target = expenses.iter().find(|e| e.amount == dec!(17.26)).unwrap();

        let updated = update_expense(
            &state,
            user_id,
            target.id,
            UpdateExpenseRequest {
                date: NaiveDate::from_ymd_opt(2026, 4, 22).unwrap(),
                account: Account::Cash,
                category: "Food".into(),
                amount: dec!(17.26),
                kind: TransactionKind::Expense,
                currency: " byn ".into(),
                description: String::new(),
            },
        )
        .await
        .unwrap();

        assert_eq!(updated.currency, "BYN");
        assert_eq!(
            updated.amount_usd,
            Some((dec!(17.26) / dec!(2.8230)).round_dp(2))
        );
    }

    #[tokio::test]
    async fn test_update_expense_rejects_whitespace_currency() {
        let (state, user_id) = registered_state().await;
        import_csv(&state, user_id, VALID_CSV).await.unwrap();
        let expenses = list_expenses(&state, user_id, &empty_query()).await.unwrap();
        let target = expenses.iter().find(|e| e.amount == dec!(17.26)).unwrap();

        let result = update_expense(
            &state,
            user_id,
            target.id,
            UpdateExpenseRequest {
                date: NaiveDate::from_ymd_opt(2026, 4, 22).unwrap(),
                account: Account::Cash,
                category: "Food".into(),
                amount: dec!(17.26),
                kind: TransactionKind::Expense,
                currency: "   ".into(),
                description: String::new(),
            },
        )
        .await;

        assert!(matches!(result, Err(AppError::BadRequest(_))));
    }

    #[tokio::test]
    async fn test_import_csv_empty_csv_returns_zero_report() {
        let (state, user_id) = registered_state().await;
        let csv = "date,account,category,amount,currency,converted amount,currency,description\n";
        let report = import_csv(&state, user_id, csv).await.unwrap();
        assert_eq!(report, ImportReport::default());
        assert_eq!(
            count_expenses(&state, user_id, &empty_query()).await.unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn test_import_csv_propagates_parse_error() {
        let (state, user_id) = registered_state().await;
        let csv = "\
date,account,category,amount,currency,converted amount,currency,description
not-a-date,Cash,Food,-10,BYN,-10,BYN,Test
";
        let result = import_csv(&state, user_id, csv).await;
        assert!(matches!(result, Err(AppError::BadRequest(_))));
        assert_eq!(
            count_expenses(&state, user_id, &empty_query()).await.unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn test_import_csv_attaches_pending_receipt() {
        let (state, user_id) = registered_state().await;
        let pdf = include_bytes!("../../../tests/fixtures/check.pdf");
        crate::common::services::receipt_service::import_receipt(&state, user_id, pdf)
            .await
            .unwrap();
        let csv = "\
date,account,category,amount,currency,converted amount,currency,description
11/2/2026,Payment card,Food,-11.51,BYN,-11.51,BYN,Euroopt
";
        let report = import_csv(&state, user_id, csv).await.unwrap();
        assert_eq!(
            report,
            ImportReport {
                imported: 1,
                duplicates: 0,
                receipts_attached: 1
            }
        );
        let report = import_csv(&state, user_id, csv).await.unwrap();
        assert_eq!(
            report,
            ImportReport {
                imported: 0,
                duplicates: 1,
                receipts_attached: 0
            }
        );
    }

    const SOSEDI_CSV: &str = "\
date,account,category,amount,currency,converted amount,currency,description
09/15/2026,Payment card,Food,-13.76,BYN,-13.76,BYN,Sosedi
";

    #[tokio::test]
    async fn test_import_bytes_html_receipt_pending() {
        let (state, user_id) = registered_state().await;
        let html = include_bytes!("../../../tests/fixtures/check3.html");
        let (outcome, conversion) = import_bytes(&state, user_id, html).await.unwrap();
        let UploadOutcome::Receipt(report) = outcome else {
            panic!("expected receipt outcome");
        };
        assert_eq!(report.status, ReceiptStatus::Pending);
        assert_eq!(report.item_count, 6);
        assert_eq!(report.total, dec!(13.76));
        assert_eq!(conversion.converted, 0);
    }

    #[tokio::test]
    async fn test_import_bytes_html_attaches_to_csv() {
        let (state, user_id) = registered_state().await;
        crate::common::services::usd_conversion::seed_usd_rate(
            &state,
            chrono::NaiveDate::from_ymd_opt(2026, 9, 15).unwrap(),
            dec!(2.8230),
        )
        .await;
        let (outcome, csv_conversion) = import_bytes(&state, user_id, SOSEDI_CSV.as_bytes())
            .await
            .unwrap();
        assert!(matches!(outcome, UploadOutcome::Csv(_)));
        assert_eq!(csv_conversion.converted, 1);

        let html = include_bytes!("../../../tests/fixtures/check3.html");
        let (outcome, conversion) = import_bytes(&state, user_id, html).await.unwrap();
        let UploadOutcome::Receipt(report) = outcome else {
            panic!("expected receipt outcome");
        };
        assert_eq!(report.status, ReceiptStatus::Attached);
        assert!(report.expense_id.is_some());
        assert_eq!(conversion.converted, 0);
    }

    #[tokio::test]
    async fn test_import_bytes_html_duplicate() {
        let (state, user_id) = registered_state().await;
        let html = include_bytes!("../../../tests/fixtures/check3.html");
        import_bytes(&state, user_id, html).await.unwrap();
        let (outcome, _) = import_bytes(&state, user_id, html).await.unwrap();
        let UploadOutcome::Receipt(report) = outcome else {
            panic!("expected receipt outcome");
        };
        assert_eq!(report.status, ReceiptStatus::Duplicate);
    }

    const OCR_TEXT: &str = "1000001\nЯблоко РБ 1кг\n1.16 x 1.072 1.24\n\
2000002\nХлеб\n1.00 x1 1.00\n\
3000003\nМолоко\n2.00 x1 2.00\n\
4000004\nСыр\n7.27 x1 7.27\n\
ИТОГО К ОПЛАТЕ 11.51\n02-11-2026 18:34\nУИ: 0000000000000000000000B1\n";

    #[tokio::test]
    async fn test_import_bytes_image_routes_through_ocr() {
        for magic in [
            &b"\xFF\xD8\xFF\xE0"[..],
            &b"\x89PNG\r\n\x1A\n"[..],
            &b"RIFF\x00\x00\x00\x00WEBP"[..],
            &b"\x00\x00\x00\x18ftypheic"[..],
        ] {
            let (state, user_id) = registered_state().await;
            let image = [magic, b" payload"].concat();
            let expected = image.clone();
            let (outcome, _) = import_bytes_with(&state, user_id, &image, move |bytes| {
                assert_eq!(bytes, expected.as_slice());
                Ok(OCR_TEXT.to_string())
            })
            .await
            .unwrap();
            let UploadOutcome::Receipt(report) = outcome else {
                panic!("expected receipt outcome");
            };
            assert_eq!(report.status, ReceiptStatus::Pending);
            assert_eq!(report.item_count, 4);
            assert_eq!(report.total, dec!(11.51));
        }
    }

    #[tokio::test]
    async fn test_import_bytes_image_ocr_error_writes_nothing() {
        let (state, user_id) = registered_state().await;
        let err = import_bytes_with(&state, user_id, b"\xFF\xD8\xFF\xE0 payload", |_| {
            Err(AppError::BadRequest(
                "detally-ocr failed (exit status: 3): no text recognized".into(),
            ))
        })
        .await
        .unwrap_err();
        assert!(
            matches!(err, AppError::BadRequest(ref msg) if msg.contains("no text recognized")),
            "{err:?}"
        );
        let receipts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM receipts")
            .fetch_one(&state.pool)
            .await
            .unwrap();
        assert_eq!(receipts, 0);
    }
}
