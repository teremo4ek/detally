# CLI Item Reports Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add a CLI `items` report over receipt line items (journal, product ranking, search) and quick period words to `items` and `stats`.

**Architecture:** `receipt_service::list_receipts` loads every receipt of a date range with its items; pure functions in `analytics_service` group and merge them; `cli/views.rs` renders; `cli/commands.rs` parses and dispatches. Period words are resolved to absolute dates inside `parse_command`, so `Command` and `execute` never touch the clock and unit tests use a fixed date.

**Tech Stack:** Rust 2024, sqlx 0.8 (SQLite), chrono 0.4, rust_decimal 1, rustyline 19. No new dependencies.

**Spec:** `docs/superpowers/specs/2026-12-14-cli-items-stats-design.md`

## Global Constraints

- Zero new dependencies: `Cargo.toml` is not touched.
- No schema change and no web/API change: `Receipt`, the DTOs and the JSON of `/api/receipts/pending` and `/api/expenses/{id}/receipt` stay as they are; `list_pending_receipts` keeps its `ORDER BY rowid` order.
- Amounts are TEXT `Decimal`: aggregate in Rust, never with `SUM()` in SQL.
- Errors go through `AppError` (`src/common/error.rs`); every parse error is `AppError::BadRequest` with the exact message from the spec's error table.
- Item amounts are always BYN; there is no `native` for `items`.
- CLI strings are English.
- Code style (CLAUDE.md): no comments unless the WHY is non-obvious, no docstrings, no dead code, no `#[allow(dead_code)]` in `src/`, prefer early return and `?`.
- Do not run `cargo fmt`: the repo is not rustfmt-clean and it would rewrite unrelated lines.
- Tests are offline and need neither `pdftotext` nor the OCR engine.
- Commit messages in English, imperative mood.

## Review Focus

1. Cyrillic casing: lower-case `find` text must match upper-case receipt names, and `top` must merge names that differ only in case — Task 4 (`test_find_items_matches_case_insensitively`, `test_top_products_merges_names_ignoring_case`).
2. Decimal rendering: a summed quantity (`1.000 + 1.000`) prints `2`, and a unit price with three decimals is not cut to two — Task 5 (`test_render_item_journal_keeps_price_precision_and_normalizes_quantity`).
3. Long product names must not move the numeric columns — Task 5 (`test_render_item_journal` pins a long name as an exact line).
4. An attached receipt whose expense was later edited to another date still shows its category — Task 6 (`test_execute_items_journal_keeps_category_for_expense_moved_out_of_range`).
5. `find` text with extra spaces around it, and an attached expense with an empty description, render cleanly — Task 5 (`test_render_item_journal` has a receipt with an empty description), Task 6 (`test_execute_items_find` runs `items find   молоко  `).

---

### Task 1: Period bounds

**Files:**
- Modify: `src/common/services/analytics_service.rs` (imports, `week_key`, `mod tests`)
- Test: `src/common/services/analytics_service.rs` (`mod tests`)

**Interfaces:**
- Consumes: `GroupBy` and `GroupBy::parse` (already in this file); the four words double as period units.
- Produces: `pub fn period_bounds(unit: GroupBy, last: bool, today: NaiveDate) -> AppResult<(NaiveDate, NaiveDate)>`; private `fn monday_of(date: NaiveDate) -> NaiveDate`, which `week_key` now calls.

- [ ] **Step 1: Write the failing tests**

Add `fn date(s: &str) -> NaiveDate` to `mod tests`, then:

```rust
#[test]
fn test_period_bounds_current() {
    let today = date("2026-12-14");
    assert_eq!(period_bounds(GroupBy::Day, false, today).unwrap(), (date("2026-12-14"), date("2026-12-14")));
    assert_eq!(period_bounds(GroupBy::Week, false, today).unwrap(), (date("2026-12-14"), date("2026-12-20")));
    assert_eq!(period_bounds(GroupBy::Month, false, today).unwrap(), (date("2026-12-01"), date("2026-12-31")));
    assert_eq!(period_bounds(GroupBy::Year, false, today).unwrap(), (date("2026-01-01"), date("2026-12-31")));
}

#[test]
fn test_period_bounds_last() {
    let today = date("2026-12-14");
    assert_eq!(period_bounds(GroupBy::Day, true, today).unwrap(), (date("2026-12-13"), date("2026-12-13")));
    assert_eq!(period_bounds(GroupBy::Week, true, today).unwrap(), (date("2026-12-07"), date("2026-12-13")));
    assert_eq!(period_bounds(GroupBy::Month, true, today).unwrap(), (date("2026-11-01"), date("2026-11-30")));
    assert_eq!(period_bounds(GroupBy::Year, true, today).unwrap(), (date("2025-01-01"), date("2025-12-31")));
}

#[test]
fn test_period_bounds_week_on_sunday() {
    let today = date("2026-12-13");
    assert_eq!(period_bounds(GroupBy::Week, false, today).unwrap(), (date("2026-12-07"), date("2026-12-13")));
    assert_eq!(period_bounds(GroupBy::Week, true, today).unwrap(), (date("2026-11-30"), date("2026-12-06")));
}

#[test]
fn test_period_bounds_year_boundary() {
    let today = date("2026-01-01");
    assert_eq!(period_bounds(GroupBy::Day, true, today).unwrap(), (date("2025-12-31"), date("2025-12-31")));
    assert_eq!(period_bounds(GroupBy::Week, false, today).unwrap(), (date("2025-12-29"), date("2026-01-04")));
    assert_eq!(period_bounds(GroupBy::Week, true, today).unwrap(), (date("2025-12-22"), date("2025-12-28")));
    assert_eq!(period_bounds(GroupBy::Month, true, today).unwrap(), (date("2025-12-01"), date("2025-12-31")));
    assert_eq!(period_bounds(GroupBy::Year, true, today).unwrap(), (date("2025-01-01"), date("2025-12-31")));
}

#[test]
fn test_period_bounds_february() {
    assert_eq!(period_bounds(GroupBy::Month, false, date("2024-02-29")).unwrap(), (date("2024-02-01"), date("2024-02-29")));
    assert_eq!(period_bounds(GroupBy::Month, true, date("2024-03-31")).unwrap(), (date("2024-02-01"), date("2024-02-29")));
    assert_eq!(period_bounds(GroupBy::Month, false, date("2026-02-10")).unwrap(), (date("2026-02-01"), date("2026-02-28")));
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test --lib period_bounds`
Expected: FAIL — compile error, `cannot find function period_bounds`.

- [ ] **Step 3: Implement `period_bounds`**

`monday_of` is the existing Monday arithmetic lifted out of `week_key`. Bounds come from chrono's checked arithmetic (`checked_sub_signed`, `checked_add_signed`, `checked_add_months`, `checked_sub_months`); `None` becomes `AppError::Internal("period out of range")`. A month starts on day 1 and ends the day before the next month starts, so the previous month is found by stepping back from day 1 (no day-clamping).

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --lib analytics_service`
Expected: PASS, including the existing `test_timeline_week_keys`.

- [ ] **Step 5: Commit**

```bash
git add src/common/services/analytics_service.rs
git commit -m "Resolve period words to date bounds"
```

---

### Task 2: Period words in the parser

**Files:**
- Modify: `src/cli/commands.rs` (`Command`, `parse_command`, `parse_stats`, `mod tests`)
- Modify: `src/cli/session.rs:32` (pass the local date)

**Interfaces:**
- Consumes: `analytics_service::period_bounds` (Task 1).
- Produces: `pub fn parse_command(line: &str, today: NaiveDate) -> AppResult<Command>`; `Command::Stats { view, kind, from, to }` unchanged in shape — `from`/`to` may now come from a period. Private to `commands.rs`: `struct DateRange { unit: Option<GroupBy>, last: bool, day: Option<NaiveDate>, from: Option<NaiveDate>, to: Option<NaiveDate> }` with `fn accept(&mut self, tokens: &mut Peekable<SplitWhitespace<'_>>, token: &str) -> AppResult<bool>` (true = token consumed) and `fn finish(self, today: NaiveDate) -> AppResult<(Option<NaiveDate>, Option<NaiveDate>)>`.

- [ ] **Step 1: Write the failing tests**

In `mod tests`, add the helpers, replace every `parse_command(` call with `parse(`, and delete `test_parse_bare_period_words_without_timeline`:

```rust
fn parse(line: &str) -> AppResult<Command> {
    parse_command(line, NaiveDate::from_ymd_opt(2026, 9, 15).unwrap())
}

fn date(s: &str) -> NaiveDate {
    NaiveDate::from_ymd_opt(s[..4].parse().unwrap(), s[5..7].parse().unwrap(), s[8..].parse().unwrap()).unwrap()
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
    assert!(matches!(parse("stats summary week").unwrap(), Command::Stats { view: Some(StatsView::Summary), .. }));
    assert!(matches!(parse("stats native week").unwrap(), Command::Stats { kind: AmountKind::Native, .. }));
}

#[test]
fn test_parse_stats_timeline_keeps_its_unit_and_takes_a_period() {
    let cmd = parse("stats timeline week").unwrap();
    assert!(matches!(cmd, Command::Stats { view: Some(StatsView::Timeline { group_by: GroupBy::Week }), from: None, to: None, .. }));

    let cmd = parse("stats timeline last week").unwrap();
    assert!(matches!(cmd, Command::Stats { view: Some(StatsView::Timeline { group_by: GroupBy::Month }), from: Some(date("2026-09-07")), to: Some(date("2026-09-13")), .. }));
}

#[test]
fn test_parse_stats_period_errors() {
    for (line, message) in [
        ("stats last", "'last' requires a period: day, week, month or year"),
        ("stats timeline week last", "'last' requires a period: day, week, month or year"),
        ("stats week from 2026-01-01", "a period cannot be combined with 'from' or 'to'"),
        ("stats from 2026-01-01 week", "a period cannot be combined with 'from' or 'to'"),
        ("stats week month", "duplicate period 'month'"),
        ("stats 5", "invalid date '5', expected format YYYY-MM-DD"),
    ] {
        assert!(parse(line).unwrap_err().to_string().contains(message), "expected '{message}' for '{line}'");
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test --lib cli::commands`
Expected: FAIL — `parse_command` takes one argument, `stats week` is rejected with "only valid right after 'timeline'".

- [ ] **Step 3: Implement `DateRange` and wire it into `parse_stats`**

`accept` handles, in this order: a `GroupBy` word (sets `unit`), `last`, `from`/`to` with their date (the existing messages stay: `'from' requires a date YYYY-MM-DD`, `invalid date '{value}', expected format YYYY-MM-DD`, `duplicate 'from'`), and a token that starts with an ASCII digit (a bare date, sets `day`). `finish` checks, in this order: `last` without a unit, a period combined with `from`/`to`, then returns the day, the resolved period, or the explicit dates. In `parse_stats`, `accept` runs before the view `match`; the `"day" | "week" | "month" | "year"` arm and the `"from" | "to"` arm are removed. `session.rs` passes `chrono::Local::now().date_naive()`.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --lib cli`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/cli/commands.rs src/cli/session.rs
git commit -m "Accept period words in stats"
```

---

### Task 3: Receipts of a date range

**Files:**
- Modify: `src/common/services/receipt_service.rs` (`CURRENCY` at line 21, `list_pending_receipts` at 932, `mod tests`)
- Test: `src/common/services/receipt_service.rs` (`mod tests`)

**Interfaces:**
- Produces: `pub async fn list_receipts(state: &AppState, user_id: Uuid, from: Option<NaiveDate>, to: Option<NaiveDate>) -> AppResult<Vec<Receipt>>` — every receipt of the user in the range, attached and pending, with items, ordered by date then rowid. `pub(crate) const CURRENCY: &str = "BYN"`. `Receipt` is unchanged.
- Private: `async fn list_receipts_matching(state, user_id, from, to, pending_only: bool) -> AppResult<Vec<Receipt>>`, `fn push_receipt_filters<'a>(qb: &mut sqlx::QueryBuilder<'a, sqlx::Sqlite>, from, to, pending_only: bool)`.

- [ ] **Step 1: Write the failing tests**

Fixtures through `import_html`: `include_str!("../../../tests/fixtures/check3.html")` (2026-09-15, 13.76 BYN, 6 items) and `check4.html` (2026-08-28, 17.37 BYN, 3 items).

```rust
#[tokio::test]
async fn test_list_receipts_includes_pending_and_attached_in_date_order() {
    let (state, user_id) = registered_state().await;
    expense_service::import_csv(&state, user_id, SOSEDI_MATCH_CSV).await.unwrap();
    import_html(&state, user_id, include_str!("../../../tests/fixtures/check3.html")).await.unwrap();
    import_html(&state, user_id, include_str!("../../../tests/fixtures/check4.html")).await.unwrap();

    let receipts = list_receipts(&state, user_id, None, None).await.unwrap();
    assert_eq!(receipts.iter().map(|r| r.date.to_string()).collect::<Vec<_>>(), ["2026-08-28", "2026-09-15"]);
    assert_eq!(receipts[0].expense_id, None);
    assert_eq!(receipts[0].items.len(), 3);
    assert_eq!(receipts[0].total, dec!(17.37));
    assert!(receipts[1].expense_id.is_some());
    assert_eq!(receipts[1].items.len(), 6);
}

#[tokio::test]
async fn test_list_receipts_date_filters() {
    // same three imports
    assert_eq!(list_receipts(&state, user_id, Some(date("2026-09-01")), None).await.unwrap().len(), 1);
    assert_eq!(list_receipts(&state, user_id, None, Some(date("2026-08-31"))).await.unwrap().len(), 1);
    assert_eq!(list_receipts(&state, user_id, Some(date("2026-09-15")), Some(date("2026-09-15"))).await.unwrap().len(), 1);
    assert!(list_receipts(&state, user_id, Some(date("2026-10-01")), None).await.unwrap().is_empty());
}

#[tokio::test]
async fn test_list_receipts_scopes_to_user() {
    // one import as the first user, a second registered user sees nothing
    assert!(list_receipts(&state, other_id, None, None).await.unwrap().is_empty());
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test --lib list_receipts`
Expected: FAIL — compile error, `cannot find function list_receipts`.

- [ ] **Step 3: Implement the query**

`list_pending_receipts` becomes `list_receipts_matching(state, user_id, None, None, true)`. Both queries alias `receipts` as `r`; the filters are ` AND r.date >= ?`, ` AND r.date <= ?`, ` AND r.expense_id IS NULL`. Order: `ORDER BY r.rowid` when `pending_only`, otherwise `ORDER BY r.date, r.rowid`; items always `ORDER BY i.position`, grouped by receipt id as today. `expense_service::push_filters` is private and unqualified, so it is not reused.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --lib receipt_service`
Expected: PASS, including `test_list_pending_receipts_groups_items_per_receipt`.

- [ ] **Step 5: Commit**

```bash
git add src/common/services/receipt_service.rs
git commit -m "List receipts of a date range with their items"
```

---

### Task 4: Item aggregations

**Files:**
- Modify: `src/common/services/analytics_service.rs` (after `timeline`, `mod tests`)
- Test: `src/common/services/analytics_service.rs` (`mod tests`)

**Interfaces:**
- Consumes: `Receipt`, `ReceiptItem` (`src/common/models/receipt.rs`).
- Produces (all in `analytics_service`, plain structs, no `Serialize`):

```rust
pub struct ItemMatch<'a> { pub receipt: &'a Receipt, pub item: &'a ReceiptItem }
pub struct DayGroup<'a> { pub date: NaiveDate, pub receipts: Vec<&'a Receipt>, pub total: Decimal }
pub struct ItemJournal<'a> {
    pub days: Vec<DayGroup<'a>>,
    pub receipts: usize,
    pub items: usize,
    pub total: Decimal,
    pub pending: usize,
    pub pending_total: Decimal,
}
pub fn journal(receipts: &[Receipt]) -> ItemJournal<'_>
pub struct FoundItems<'a> { pub lines: Vec<ItemMatch<'a>>, pub total: Decimal }
pub fn find_items(receipts: &[Receipt], needle: &str) -> FoundItems<'_>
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
pub fn top_products(receipts: &[Receipt], needle: Option<&str>, limit: usize) -> TopProducts
```

`journal` relies on the date order of `list_receipts` (it groups consecutive equal dates). The private `fn item_lines<'a>(receipts: &'a [Receipt], needle: Option<&str>) -> impl Iterator<Item = ItemMatch<'a>> + 'a` feeds both `find_items` and `top_products`. A needle matches `name.to_lowercase().contains(&needle.to_lowercase())`.

- [ ] **Step 1: Write the failing tests**

Test helpers in `mod tests`: `fn item(name: &str, unit_price: Decimal, quantity: Decimal, total: Decimal) -> ReceiptItem` and `fn receipt(date: &str, total: Decimal, attached: bool, items: Vec<ReceiptItem>) -> Receipt` (`attached` sets a random `expense_id`).

```rust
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
fn test_find_items_matches_case_insensitively() {
    let receipts = [receipt("2026-12-14", dec!(4), true, vec![
        item("МОЛОКО ДЕТ.ДЕПИ 3.2% 250МЛ", dec!(0.82), dec!(1.000), dec!(0.82)),
        item("Молоко Пит. 1Л", dec!(2.98), dec!(1.000), dec!(2.98)),
        item("ХЛЕБЦЫ", dec!(1.39), dec!(1.000), dec!(1.39)),
    ])];
    let result = find_items(&receipts, "молОко");
    assert_eq!(result.lines.len(), 2);
    assert_eq!(result.lines[0].item.name, "МОЛОКО ДЕТ.ДЕПИ 3.2% 250МЛ");
    assert_eq!(result.total, dec!(3.80));
    assert!(find_items(&receipts, "zzz").lines.is_empty());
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
    assert_eq!(top_products(&receipts, Some("а"), 10).products[0].name, "А");
    assert_eq!(top_products(&receipts, Some("zzz"), 10).products.len(), 0);
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test --lib top_products`
Expected: FAIL — compile error, `cannot find function top_products`.

- [ ] **Step 3: Implement the aggregations**

`journal` groups with `receipts.chunk_by(|a, b| a.date == b.date)`. `top_products` accumulates in a `BTreeMap` keyed by the lower-cased name: the display name is the first casing seen, and `purchases` counts a receipt only when its id differs from the last one seen for that product (lines of one receipt are contiguous). Share is `(amount / total_amount * 100).round_dp(1)`, zero when the total is zero (`Decimal / 0` panics). Sort by amount descending, then name; truncate to `limit`; `shown_amount` sums the kept rows.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --lib analytics_service`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/common/services/analytics_service.rs
git commit -m "Aggregate receipt items into a journal, a search and a ranking"
```

---

### Task 5: Views

**Files:**
- Modify: `src/cli/views.rs` (new renderers after `render_pending_receipts`, `mod tests`)
- Test: `src/cli/views.rs` (`mod tests`)

**Interfaces:**
- Consumes: `ItemJournal`, `FoundItems`, `TopProducts` (Task 4); `receipt_service::CURRENCY` (Task 3).
- Produces:

```rust
pub fn render_item_journal(journal: &ItemJournal<'_>, expenses: &HashMap<Uuid, &Expense>, from: Option<NaiveDate>, to: Option<NaiveDate>) -> String
pub fn render_top_products(top: &TopProducts, needle: Option<&str>, from: Option<NaiveDate>, to: Option<NaiveDate>) -> String
pub fn render_found_items(found: &FoundItems<'_>, needle: &str, from: Option<NaiveDate>, to: Option<NaiveDate>) -> String
```

Layouts (the spec's samples; `{range}` is a single date when `from == to`):

- Receipt line: `  {total:>8} {currency}  {account:<12}  {details}` — `details` is `{description}  {category}`, just `{category}` when the description is empty, or dim `pending`.
- Item line: `    {price:>8} x {qty:<6} {total:>8}  {name}`.
- Ranking row: `{qty:>5}  {bought:>6}  {amount:>8}  {share:>5}%  {name}` under the bold header `  Qty  Bought    Amount  Share  Product`.
- Search row: `{date}  {price:>8} x {qty:<6} {total:>8}  {name}`.
- Day header and journal totals are bold; the ranking and search footers are plain.

Formatting rule: amounts go through `round_dp(2)` and two decimals; a unit price prints at its stored precision; a quantity prints through `normalize()`. Cells are padded as strings before any `style::*` wrapping.

- [ ] **Step 1: Write the failing tests**

```rust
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
fn test_render_item_journal() {
    let _guard = super::super::style::lock_style();
    let attached = expense_with("Euroopt", "Food");
    let bare = expense_with("", "House");
    let receipts = [
        Receipt { date: date("2026-12-14"), total: dec!(4.23), account: Account::PaymentCard, expense_id: Some(attached.id), items: vec![
            item("Яблоко РБ 1кг", dec!(1.16), dec!(1.072), dec!(1.24)),
            item("Риет-салат \"САМОЕ ВРЕМЯ\"(ветч/сыр)140г", dec!(2.99), dec!(1), dec!(2.99)),
        ], ..base_receipt() },
        Receipt { date: date("2026-12-14"), total: dec!(1.39), account: Account::Cash, expense_id: Some(bare.id), items: vec![
            item("ХЛЕБЦЫ ПОЛОЦКИЕ РЖАН.ЭКСТРУЗИОННЫЕ.80Г", dec!(1.39), dec!(1.000), dec!(1.39)),
        ], ..base_receipt() },
    ];
    let expenses = HashMap::from([(attached.id, &attached), (bare.id, &bare)]);
    let out = render_item_journal(&crate::common::services::analytics_service::journal(&receipts), &expenses, Some(date("2026-12-14")), Some(date("2026-12-14")));
    assert_eq!(out, "\
Receipts 2026-12-14

2026-12-14  2 receipts  5.62 BYN
      4.23 BYN  Payment card  Euroopt  Food
        1.16 x 1.072      1.24  Яблоко РБ 1кг
        2.99 x 1          2.99  Риет-салат \"САМОЕ ВРЕМЯ\"(ветч/сыр)140г
      1.39 BYN  Cash          House
        1.39 x 1          1.39  ХЛЕБЦЫ ПОЛОЦКИЕ РЖАН.ЭКСТРУЗИОННЫЕ.80Г

2 receipts, 3 items, 5.62 BYN");
}
```

Add `test_render_item_journal_pending_and_colored` (same receipts with the second one pending and style enabled: the day header and totals carry `\x1b[1m`, the receipt line ends with `\x1b[90mpending\x1b[0m`, totals are `2 receipts, 3 items, 5.62 BYN (1 pending, 1.39 BYN)`), `test_render_item_journal_keeps_price_precision_and_normalizes_quantity` (one line with unit price `0.829` and quantity `2.000`, and a 70-character name: both lines exact), `test_render_top_products` (a `TopProducts` with one product: quantity `4.000`, purchases 2, amount `11.96`, share `14.2`, total 87 products, `shown_amount 38.20`, `total_amount 84.10`, needle `"молоко"`, range December: exact header, the row `    4       2     11.96   14.2%  {name}`, footer `Top 1 of 87 products, 38.20 of 84.10 BYN`; and with `total_products == 1` the footer `1 product, 11.96 BYN`), `test_render_found_items` (two lines, 2.98 and 0.82: exact rows and `2 lines, 3.80 BYN`; one line → `1 line, 2.98 BYN`).

Test helpers in `mod tests`: `fn date(&str) -> NaiveDate`, `fn item(name: &str, unit_price: Decimal, quantity: Decimal, total: Decimal) -> ReceiptItem`, `fn base_receipt() -> Receipt` (the literal from `test_render_pending_receipts` with empty items) and `fn expense_with(description: &str, category: &str) -> Expense`.

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test --lib cli::views`
Expected: FAIL — compile error, `cannot find function render_item_journal`.

- [ ] **Step 3: Implement the renderers**

Private helpers: `fn range_label(from: Option<NaiveDate>, to: Option<NaiveDate>) -> String`, `fn money(amount: Decimal) -> String`, and a plural helper for `receipt(s)`, `item(s)`, `line(s)`, `product(s)`. The ranking footer is `Top {shown} of {total_products} products, {shown_amount} of {total_amount} BYN`, or `{n} products, {amount} BYN` when every product is shown.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --lib cli::views`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/cli/views.rs
git commit -m "Render the item journal, ranking and search"
```

---

### Task 6: The `items` command

**Files:**
- Modify: `src/cli/commands.rs` (`Command`, `parse_command`, new `parse_items`, `execute`, `mod tests`)

**Interfaces:**
- Consumes: `DateRange` (Task 2), `receipt_service::list_receipts` (Task 3), the aggregations (Task 4), the renderers (Task 5), `expense_service::get_user_expenses(state, user_id, from, to, description)`.
- Produces: `Command::Items { top: Option<usize>, find: Option<String>, from: Option<NaiveDate>, to: Option<NaiveDate> }`; private `fn split_find(rest: &str) -> Option<(&str, &str)>` (options before the `find` token, the trimmed text after it), `fn parse_items(rest: &str, today: NaiveDate) -> AppResult<Command>`, `const DEFAULT_TOP: usize = 10`.

- [ ] **Step 1: Write the failing parse tests**

```rust
#[test]
fn test_parse_items_forms() {
    assert!(matches!(parse("items").unwrap(), Command::Items { top: None, find: None, from: None, to: None }));
    for (line, from, to) in [
        ("items week", "2026-09-14", "2026-09-20"),
        ("items last week", "2026-09-07", "2026-09-13"),
        ("items 2026-12-10", "2026-12-10", "2026-12-10"),
        ("items top 2026-12-10", "2026-12-10", "2026-12-10"),
    ] {
        assert!(matches!(parse(line).unwrap(), Command::Items { from: Some(f), to: Some(t), .. } if f == date(from) && t == date(to)), "{line}");
    }
    assert!(matches!(parse("items top").unwrap(), Command::Items { top: Some(10), .. }));
    assert!(matches!(parse("items top 5").unwrap(), Command::Items { top: Some(5), .. }));
    assert!(matches!(parse("items week find   молоко  ").unwrap(), Command::Items { find, .. } if find.as_deref() == Some("молоко")));
    assert!(matches!(parse("items find молоко top").unwrap(), Command::Items { find, top: None, .. } if find.as_deref() == Some("молоко top")));
    assert!(matches!(parse("items top 5 find молоко").unwrap(), Command::Items { top: Some(5), find, .. } if find.as_deref() == Some("молоко")));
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
        ("items 2026-13-01", "invalid date '2026-13-01', expected format YYYY-MM-DD"),
    ] {
        assert!(parse(line).unwrap_err().to_string().contains(message), "expected '{message}' for '{line}'");
    }
}
```

- [ ] **Step 2: Write the failing execute tests**

Fixtures: `upload tests/fixtures/check3.html` and `check4.html`; an attached receipt comes from importing an inline CSV (`15/09/2026,Payment card,Food,-13.76,BYN,-13.76,BYN,Sosedi`) before the upload.

```rust
#[tokio::test]
async fn test_execute_items_empty() {
    let (state, user_id) = registered_state().await;
    // parse("items") then execute
    assert_eq!(text, "No receipts found for the selected period.");
}

#[tokio::test]
async fn test_execute_items_journal() {
    // upload both HTML fixtures, then "items"
    assert!(text.starts_with("Receipts for all dates\n\n2026-08-28  1 receipt  17.37 BYN\n"));
    assert!(text.contains("     17.37 BYN  Payment card  pending\n        2.94 x 1          2.94  ПЕЧЕНЬЕ ОВС.УМНЫЙ ВЫБОР ВИКТОРИЯ 300Г"));
    assert!(text.contains("        3.94 x 1          3.49  ПЕЧЕНЬЕ СПАРТАК ВЕСЕННЯЯ РАПСОДИЯ 300Г"));
    assert!(text.contains("        16.99 x 0.644     10.94  П/Ф ЦЫПЛ.БРОЙЛ.ФИЛЕ ПО-ОСОБЕННОМУ 1КГ"));
    assert!(text.ends_with("2 receipts, 9 items, 31.13 BYN (2 pending, 31.13 BYN)"));
}

#[tokio::test]
async fn test_execute_items_journal_attached_shows_expense() {
    // CSV then check3.html, then "items"
    assert!(text.contains("     13.76 BYN  Payment card  Sosedi  Food\n"));
    assert!(text.ends_with("1 receipt, 6 items, 13.76 BYN"));
    assert!(!text.contains("pending"));
}

#[tokio::test]
async fn test_execute_items_journal_keeps_category_for_expense_moved_out_of_range() {
    // CSV, check3.html, then expense_service::update_expense moves the expense to 2026-10-15; "items 2026-09-15"
    assert!(text.contains("Sosedi  Food"));
}

#[tokio::test]
async fn test_execute_items_period_words() {
    // both fixtures; "today" is 2026-09-15 in parse()
    // "items week"      -> starts with "Receipts 2026-09-14 - 2026-09-20", ends with "1 receipt, 6 items, 13.76 BYN (1 pending, 13.76 BYN)"
    // "items last month" -> starts with "Receipts 2026-08-01 - 2026-08-31", ends with "1 receipt, 3 items, 17.37 BYN (1 pending, 17.37 BYN)"
    // "items last day"   -> "No receipts found for the selected period."
}

#[tokio::test]
async fn test_execute_items_top() {
    // both fixtures
    // "items top 3" -> starts with "Top products for all dates\n\n", contains "    0.644       1     10.94   35.1%  П/Ф ЦЫПЛ.БРОЙЛ.ФИЛЕ ПО-ОСОБЕННОМУ 1КГ", ends with "Top 3 of 8 products, 19.42 of 31.13 BYN"
    // "items top"   -> ends with "8 products, 31.13 BYN"
    // "items top 5 find МОЛОКО" -> starts with "Top products matching \"МОЛОКО\" for all dates", ends with "3 products, 7.38 BYN"
}

#[tokio::test]
async fn test_execute_items_find() {
    // both fixtures; "items find   молоко  "
    assert!(text.starts_with("Items matching \"молоко\" for all dates\n\n"));
    assert!(text.contains("2026-09-15      0.82 x 1          0.82  МОЛОКО ДЕТ.ДЕПИ 3.2% 250МЛ"));
    assert!(text.ends_with("4 lines, 7.38 BYN"));
    // "items find zzz" -> "No items matching \"zzz\"."
    // "items top 5 find zzz" -> the same message
}

#[tokio::test]
async fn test_execute_stats_period_word() {
    // WEEK_CSV: 9/13/2026 -10 BYN and 9/15/2026 -30 BYN, imported with native amounts
    // "stats native week"      -> contains "30.00 BYN", not "10.00 BYN"
    // "stats native last week" -> contains "10.00 BYN", not "30.00 BYN"
}
```

- [ ] **Step 3: Run the tests to verify they fail**

Run: `cargo test --lib cli::commands`
Expected: FAIL — `unknown command 'items'`.

- [ ] **Step 4: Implement `Command::Items`, `split_find`, `parse_items` and the `execute` arm**

`split_find` walks `rest.split_inclusive(char::is_whitespace)` and splits at the first part whose `trim_end()` is `find`. In `parse_items`, `DateRange::accept` runs first; `top` takes the next token only when it is all ASCII digits (`parse::<usize>`, must be `> 0`), otherwise `DEFAULT_TOP`; anything else is `unknown items option`. An empty `find` text is `'find' requires text`.

`execute`, by early return: no receipts → `No receipts found for the selected period.`; `top` set → `top_products` (empty products with a `find` → `No items matching "{needle}".`) → `render_top_products`; `find` set → `find_items` (empty → the same message) → `render_found_items`; otherwise `get_user_expenses(state, user_id, None, None, None)` into a `HashMap<Uuid, &Expense>` → `journal` → `render_item_journal`.

- [ ] **Step 5: Run the tests to verify they pass**

Run: `cargo test --lib cli`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add src/cli/commands.rs
git commit -m "Add the items command"
```

---

### Task 7: Help, completion and docs

**Files:**
- Modify: `src/cli/views.rs` (`render_help`, `test_render_help_matches_legacy_layout`)
- Modify: `src/cli/line_io.rs` (`COMMANDS`, `STATS_WORDS`, `complete_line`, `mod tests`)
- Modify: `README.md` (CLI Mode, lines 240-254)
- Modify: `CLAUDE.md` (Gotchas)

**Interfaces:**
- Produces: `const ITEMS_WORDS: &[&str] = &["day", "week", "month", "year", "last", "top", "find", "from", "to"]` in `line_io.rs`.

- [ ] **Step 1: Write the failing tests**

Update `test_render_help_matches_legacy_layout` with three rows after `stats timeline` (name column stays 62 wide, one row per form) and the new footnotes:

```text
  items                                                           receipt items by day and receipt (BYN, pending receipts included)
  items top [N]                                                   top products by amount spent (default 10)
  items find <text>                                               receipt lines whose name contains the text; the text is the rest of the line
Dates are YYYY-MM-DD, or a period for 'stats' and 'items': day, week, month, year, optionally 'last'.
Amounts are in USD; add 'native' for original currencies. Item amounts are always BYN.
```

In `line_io.rs`: `test_complete_items_words` (`items ` → `ITEMS_WORDS`; `items to` → `["top"]`; `items fin` → `["find"]`; `items da` → `["day"]`) and `test_complete_stats_last` (`stats la` → `["last"]`).

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test --lib cli`
Expected: FAIL — help text and completion lists do not know `items`.

- [ ] **Step 3: Add the rows, the words and the docs**

`COMMANDS` gets `"items"` after `"stats"`; `STATS_WORDS` gets `"last"`; `complete_line` maps `Some("items")` to `ITEMS_WORDS`. README CLI Mode table gets rows for `items`, `items top [N]` / `items find <text>` and the period filter (`day|week|month|year` `[last]`, or a date), plus one sentence after the USD one: item amounts are always in BYN and pending receipts are included and marked. CLAUDE.md Gotchas gets one line: formatting a `Decimal` with a precision (`{:.2}`) truncates instead of rounding — `round_dp` first; summed quantities print through `normalize()`.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --lib cli`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/cli/views.rs src/cli/line_io.rs README.md CLAUDE.md
git commit -m "Document items in help, completion and README"
```

---

### Task 8: Integration tests

**Files:**
- Modify: `tests/cli_tests.rs`

**Interfaces:**
- Consumes: the real binary through the existing `run_cli` and `html_fixture_path` helpers.

The binary uses the real clock, so only absolute forms are covered here.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn cli_items_journal_lists_pending_receipts() {
    // register, upload check3.html, "items"
    assert!(out.contains("Receipts for all dates"));
    assert!(out.contains("2026-09-15  1 receipt  13.76 BYN"));
    assert!(out.ends_with("1 receipt, 6 items, 13.76 BYN (1 pending, 13.76 BYN)\nBye!"));
}

#[test]
fn cli_items_top_find_and_date_forms() {
    // register, upload check3.html and check4.html
    // "items top 3"        -> "Top 3 of 8 products, 19.42 of 31.13 BYN"
    // "items find МОЛОКО"  -> "4 lines, 7.38 BYN"
    // "items find zzz"     -> "No items matching \"zzz\"."
    // "items 2026-09-15"   -> contains "13.76 BYN", not "17.37 BYN"
    // "items from 2026-10-01" -> "No receipts found for the selected period."
}

#[test]
fn cli_items_errors_keep_the_session() {
    // "items last", "items native", then "exit"
    assert!(out.contains("Error: 'last' requires a period: day, week, month or year"));
    assert!(out.contains("Error: unknown items option 'native'"));
    assert!(out.contains("Bye!"));
}

#[test]
fn cli_stats_bare_date() {
    // register, upload monefy.csv, "stats 2026-04-22 native"
    assert!(out.contains("50.57 BYN")); // 17.26 + 15.31 + 18.00, the only rows dated 2026-04-22
    assert!(out.contains("32.57 BYN"));
    assert!(!out.contains("100.00 BYN")); // the deposit is dated 2026-05-01
}
```

- [ ] **Step 2: Run the tests to verify they fail or pass**

Run: `cargo test --test cli_tests`
Expected: the four new tests PASS (the feature is complete; they pin the binary-level behavior). A failure here is a real defect — fix it before committing.

- [ ] **Step 3: Run everything**

Run: `cargo clippy && cargo test`
Expected: no warnings, all tests PASS.

- [ ] **Step 4: Commit**

```bash
git add tests/cli_tests.rs
git commit -m "Cover the items command in the CLI integration tests"
```

---

## Manual check

On a throwaway database only (a debug build must never touch real data):

```sh
DATABASE_URL=sqlite:/tmp/detally-items-smoke.db cargo run -- cli
```

Continue as the debug user, `upload tests/fixtures/check3.html` and `upload tests/fixtures/check4.html`, then compare `items`, `items top 3`, `items find МОЛОКО`, `items 2026-09-15`, `stats week native`, `stats last week` and `help` with the spec's samples. Remove `/tmp/detally-items-smoke.db` afterwards.
