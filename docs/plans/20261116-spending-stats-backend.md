# Spending Stats — Backend (hybrid breakdown API)

## Overview
New analytics endpoint `GET /api/analytics/spending` that answers "where did the money go" on two levels at once: receipt-backed expenses are unpacked into their products (`receipt_items`), expenses without receipts stay as categories. Returns the hybrid segment list for a donut chart plus a top-10 products list. Fully shippable alone (curl/CLI-testable); the frontend tab is a separate plan (`20261116-spending-stats-frontend.md`) that consumes only the API contract below.

## Context (from discovery)
- `src/common/services/analytics_service.rs` — pure aggregation fns + `#[cfg(test)]` tests; handlers are thin wrappers
- `src/web/handlers/analytics.rs` — handler pattern: `State` + `AuthUser` + `Query<AnalyticsQuery>` → `AppResult<Json<serde_json::Value>>`, via `expense_service::get_user_expenses`
- `src/web/routes.rs` — protected analytics routes live at lines 27–30; static assets are `include_str!`-embedded
- `src/common/models/dto.rs` — `AnalyticsQuery { from, to, description, group_by }`, breakdown DTOs with `Decimal` fields (serialized as strings by rust_decimal default)
- `src/common/models/receipt.rs` — `Receipt { expense_id: Option<Uuid>, items: Vec<ReceiptItem>, … }`, `ReceiptItem { name, total, … }`
- `src/common/services/receipt_service.rs` — `get_expense_receipt` already maps receipt rows + items; reuse its row mapping for a user-wide fetch
- `src/common/helpers/nbrb.rs` — NBRB API call only (`get_rate`, `Currency`); the `nbrb_rates` cache lives as private fns in `src/common/services/usd_conversion.rs` (`cached_rate`/`store_rate`, key `date + currency + base_currency`, TEXT) — mirror that SQL precedent
- `migrations/0001_init.sql` — schema already has everything needed (`receipt_items` included). **No schema changes, no new migrations**
- `tests/fixtures/check3.html` / `check4.html` — Соседи receipts, importable via HTML path **without pdftotext**; `monefy.csv`, `receipt_match.csv` for CSV side
- `tests/expenses_tests.rs` — existing receipt-import integration tests to mirror for fixture expectations

## Development Approach
- **Testing approach**: Regular (code first, then tests in the same task)
- Before Task 2: create GitHub issue (English) in teremo4ek/rust_ex describing this endpoint, branch `feature/<issue>-spending-stats-backend` from main
- Complete each task fully before moving to the next; `cargo clippy` + `cargo test` green before declaring a task done
- No comments unless WHY is non-obvious; no docstrings; early returns; no new `AppError` variants
- Money is `rust_decimal::Decimal` end-to-end; JSON money fields are strings; never `SUM(amount)` in SQL — Decimal aggregation in Rust

## Testing Strategy
- **Unit tests** in `analytics_service::tests`: table-driven `normalize_product_name` cases; `spending()` aggregation cases
- **Integration tests** in new `tests/spending.rs` via `create_test_app()` + `register_and_login()` + `tower::ServiceExt::oneshot`; use `check3.html` (HTML path — no pdftotext needed) + an inline CSV crafted to match its date/total so the receipt attaches, mirroring `receipt_match.csv`'s technique
- NBRB rate for the non-BYN test: seed `nbrb_rates` in-crate / `common::seed_rate(s)` in integration tests (offline, no network)

## Progress Tracking
- Mark completed items with `[x]` immediately when done
- Add newly discovered tasks with ➕ prefix; blockers with ⚠️ prefix
- Update this plan if scope changes

## Solution Overview
Server-side aggregation (decided in brainstorm): the client renders, the server owns Decimal math and name normalization. Normalization happens at query time — `receipt_items.name` stays raw in the DB, rules can evolve without migrations.

Aggregation semantics (pure fn `spending()`):
1. Take period expenses with `kind == Expense` only (income ignored entirely)
2. Expense with attached receipt → its `receipt_items` are aggregated by normalized product name; the category does NOT appear. Receipt-backed expense with **zero items** → falls back to a category segment (money must not vanish from the donut)
3. Expense without receipt → one segment per category (`source: category`)
4. Expense without receipt whose currency is not BYN (**case-insensitive** — `byn`/`Byn` from CSV is BYN, mirroring `UPPER(currency)` normalization in `usd_conversion.rs`): convert via cached `nbrb_rates` (`amount * rate`, rate = BYN per unit); **no cached rate → counts in `total_expense` but is skipped from segments** (donut must not lie about proportions). Cached-only, no NBRB API calls on the stats path
5. `receipt_amount` = Σ amounts of receipt-backed expenses (receipts attach only to BYN expenses, so this is well-defined BYN)
6. Segments sorted by amount DESC — collapse buckets take their place in that order by amount, not pinned last; products beyond top-8 collapse into `Other (receipts)` (`source: product_group`), categories beyond top-4 collapse into `Other (categories)` (`source: category_group`); buckets only emitted when non-empty; max 14 segments. `count` semantics per segment: product → distinct receipts containing it; category → number of contributing expenses; bucket → sum of member counts
7. `top_products`: top-10 by amount; `amount` = Σ `receipt_items.total`, `count` = number of **distinct receipts** containing the product, `avg_price` = `amount / count` rounded `round_dp(2)`
8. Division guards: `total > 0`, `count > 0`, `rate > 0`

API contract (both plans build on exactly this):
```
GET /api/analytics/spending?from=2026-11-01&to=2026-11-30
{
  "total_expense": "482.50",
  "receipt_amount": "312.80",
  "segments": [
    {"label":"Other (receipts)","amount":"118.40","source":"product_group","count":31},
    {"label":"Transport","amount":"90.00","source":"category","count":4},
    {"label":"МОЛОКО","amount":"42.10","source":"product","count":7}
  ],
  "top_products": [
    {"label":"МОЛОКО","amount":"42.10","count":7,"avg_price":"6.01"}
  ]
}
```
Product/category labels are user data (МОЛОКО, Transport as imported); collapse-bucket labels are English ("Other (receipts)", "Other (categories)") — English UI strings convention. No `percentage` field: the frontend derives display % from amounts.

## Technical Details
- `normalize_product_name(s: &str) -> String`: trim + uppercase → split on whitespace → drop every token matching `^\d+([.,]\d+)?(%|Л|МЛ|КГ|Г|ШТ)?$` (digits + optional unit, case-insensitive, **anywhere** in the name) → keep pure-digit tokens without unit (`ЧАЙ 46` stays) → if nothing remains, return original trimmed string → collapse repeated spaces
  - `МОЛОКО 3.2% П/Э 0.9Л` → `МОЛОКО П/Э`; `ХЛЕВ БОРОД. 400Г` → `ХЛЕВ БОРОД.`; `СОК 1Л` → `СОК`
  - Implement without regex crate (project keeps deps minimal): parse each token by hand — leading digits, optional `.`/`,` + digits, unit suffix from the set required for a drop
- `spending(expenses: &[Expense], receipts: &[Receipt], rates: &HashMap<(NaiveDate, String), Decimal>) -> SpendingResponse` — pure, no async, DB-free (unit-testable); currency keys are uppercased strings, BYN matched case-insensitively
- Pending receipts (`expense_id == None`) contribute nothing (their money is not in expenses)
- `receipt_service::get_user_receipts_with_items(state, user_id) -> AppResult<Vec<Receipt>>` — reuse the existing receipt row → `Receipt` mapping, but load items with the batched JOIN pattern of `list_pending_receipts` (one query for all user receipts, not the per-receipt N+1 of `get_expense_receipt`) (runtime `query_as`/`QueryBuilder`, `#[derive(FromRow)]`, no `query!` macros)
- `nbrb::cached_byn_rates(state, pairs: &[(NaiveDate, String)]) -> AppResult<HashMap<(NaiveDate, String), Decimal>>` — cache-only read (SQL mirrors `cached_rate` in `usd_conversion.rs`) for distinct non-BYN `(date, currency)` pairs of the period's expenses, currency uppercased; misses simply absent from the map
- Handler `spending` in `handlers/analytics.rs` mirrors `by_category`: fetch expenses → fetch receipts → build rate pairs → call pure fn → `Json(serde_json::to_value(...).unwrap())`
- New DTOs in `dto.rs`: `SpendingResponse`, `SpendingSegment { label, amount, source, count }`, `SegmentSource { Product, Category, ProductGroup, CategoryGroup }` (`#[serde(rename_all = "snake_case")]`), `TopProduct { label, amount, count, avg_price }`

## What Goes Where
- **Implementation Steps** (`[ ]` checkboxes): everything in this repo — code, tests, docs
- **Post-Completion** (no checkboxes): manual curl against a real dev DB, GitHub PR merge

## Implementation Steps

### Task 1: Setup — issue and branch
- [ ] create GitHub issue in teremo4ek/rust_ex (English): "Add GET /api/analytics/spending — hybrid category/product spending breakdown"
- [ ] branch `feature/<issue>-spending-stats-backend` from main

### Task 2: normalize_product_name

**Files:**
- Modify: `src/common/services/analytics_service.rs`

- [ ] implement `pub fn normalize_product_name(s: &str) -> String` per Technical Details (hand-rolled token parser, no regex crate)
- [ ] unit tests: table-driven success cases with real Euroopt/Соседи patterns (`МОЛОКО 3.2% П/Э 0.9Л` → `МОЛОКО П/Э`, `ХЛЕВ БОРОД. 400Г` → `ХЛЕВ БОРОД.`, `СОК 1Л` → `СОК`, `ЧАЙ 46` stays, `0.9Л` alone → original)
- [ ] unit tests: edge cases (empty string, single unit token, mixed separators `3,2%`, lowercase input, repeated spaces)
- [ ] run `cargo test --lib` — must pass before Task 3

### Task 3: SpendingResponse DTOs + spending() pure fn

**Files:**
- Modify: `src/common/models/dto.rs`
- Modify: `src/common/services/analytics_service.rs`

- [ ] add `SpendingResponse`, `SpendingSegment`, `SegmentSource`, `TopProduct` DTOs to `dto.rs`
- [ ] implement `pub fn spending(expenses, receipts, rates) -> SpendingResponse` with the 8 aggregation rules from Solution Overview
- [ ] unit tests: mixed receipt/non-receipt expenses → product segments + category segments, no category for receipt-backed expense
- [ ] unit tests: receipt-backed expense with zero items falls back to category segment
- [ ] unit tests: top-8 product collapse into `Other (receipts)`, top-4 category collapse into `Other (categories)`, buckets absent when empty
- [ ] unit tests: `count` = distinct receipts (same product in 3 receipts, twice in one → count 3), `avg_price` rounding, income rows ignored, empty input → zero totals + empty vectors
- [ ] unit tests: non-BYN without receipt — rate present converts, rate absent skipped from segments but kept in `total_expense`; lowercase `byn` treated as BYN
- [ ] run `cargo test --lib` — must pass before Task 4

### Task 4: DB plumbing — user receipts with items + cached rates

**Files:**
- Modify: `src/common/services/receipt_service.rs`
- Modify: `src/common/helpers/nbrb.rs`

- [ ] add `get_user_receipts_with_items(state, user_id) -> AppResult<Vec<Receipt>>`: reuse the `ReceiptRow` mapping, load items via the batched JOIN pattern of `list_pending_receipts` (no per-receipt N+1)
- [ ] add `cached_byn_rates(state, pairs) -> AppResult<HashMap<(NaiveDate, String), Decimal>>` — cache-only SELECT from `nbrb_rates`, no API calls
- [ ] unit-test both fns against an in-memory `AppState` pool (codebase precedent: receipt_service/usd_conversion tests); Task 5 integration tests cover the endpoint path
- [ ] run `cargo test --lib` — must pass before Task 5

### Task 5: Handler, route, integration tests

**Files:**
- Modify: `src/web/handlers/analytics.rs`
- Modify: `src/web/routes.rs`
- Create: `tests/spending.rs`

- [ ] add `pub async fn spending` handler following the `by_category` pattern (expenses → receipts → rates → pure fn)
- [ ] register `GET /api/analytics/spending` in `create_router` next to the other analytics routes
- [ ] integration test: import `check3.html` receipt + inline CSV row matching its date/total (attaches) + extra category-only rows → assert product segment (normalized item name from the fixture), category segment, `receipt_amount`, `total_expense`
- [ ] integration test: date window excluding the receipt date → product segments gone, category-only segments remain
- [ ] integration test: empty period → `total_expense "0"`, empty `segments`/`top_products`; unauthenticated request → 401
- [ ] integration test: non-BYN expense with `common::seed_rate` → converted segment; without rate → skipped from segments but in total
- [ ] run `cargo test` — full suite green before Task 6

### Task 6: Verify acceptance criteria
- [ ] verify every rule from Solution Overview against the endpoint (spot-check with one `oneshot` run or a debug `cargo run` + curl)
- [ ] verify edge cases: zero-item receipt fallback, collapse buckets, pending receipts excluded
- [ ] `cargo clippy` — zero warnings
- [ ] `cargo test` — full suite green
- [ ] verify no schema/migration changes were made

### Task 7: [Final] Documentation and wrap-up
- [ ] update CLAUDE.md: one line for the new endpoint under Architecture (analytics list) if the section enumerates endpoints; note query-time normalization in Gotchas only if it changes behavior others rely on
- [ ] push branch, open PR referencing the issue
- [ ] after PR merge, `mkdir -p docs/plans/completed` and move this plan there

## Post-Completion
**Manual verification:**
- `cargo run` + curl `/api/analytics/spending` with the debug user token against a real dev DB with imported history — eyeball segment proportions and `receipt_amount/total_expense` coverage

**External system updates:**
- PR merge into main; frontend plan (`20261116-spending-stats-frontend.md`) starts after
