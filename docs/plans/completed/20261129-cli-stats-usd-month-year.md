# CLI stats: USD by default + month/year timeline grouping

## Overview
CLI `stats` today aggregates the raw `amount` column, silently mixing currencies in one sum, and `timeline` only groups by day/week. This plan makes **USD the default display currency** (aggregating the `amount_usd` column filled at import time), adds a **`native` keyword** to opt back into original-currency sums (with a warning when the selection mixes currencies), and extends timeline grouping with **month and year** (month becomes the CLI default). The web timeline endpoint gains month/year via the same shared enum; its own default stays `day`. No schema changes, no new dependencies, DTOs unchanged.

## Context (from discovery)
- `src/common/services/analytics_service.rs` — pure aggregation fns (`summary`, `summary_usd`, `by_category`, `by_account`, `timeline(&[Expense], &str)`); period keys are strings sorted lexicographically; unit tests in-file
- `src/cli/commands.rs` — `Command::Stats { view, from, to }`; a CLI-local `GroupBy { Day, Week }` enum mapped to `&str` before calling the service (double mapping to remove); `parse_stats` uses a peekable token loop with `from`/`to` parsing as the positional-modifier precedent
- `src/cli/views.rs` — `render_help` pads the command column to width 51; `test_render_help_matches_legacy_layout` pins the exact layout
- `src/cli/line_io.rs` — `STATS_WORDS` (summary, category, account, timeline, day, week, from, to) drives Tab completion
- `src/web/handlers/analytics.rs` — `summary` calls `convert_to_usd` then `summary_usd` (already USD); `by_category`/`by_account`/`timeline` aggregate native amounts; `group_by` is a free-form string with silent `day` default
- `src/common/services/usd_conversion.rs` — `amount_usd`: BYN via NBRB cache→API, USD copied, other currencies stay NULL (best-effort, retried on next upload); `import_bytes` always runs `convert_to_usd` after import
- `tests/cli_tests.rs` — `seed_rate_for(db_url, date)` / `seed_fixture_rates(db_url)` already seed `nbrb_rates` offline into the temp sqlite file before spawning the real binary; lib crate is `expense_tracker`
- `src/cli/session.rs` — `test_register_upload_stats` asserts only `"Total income"` (no sums), expected to stay green under the new USD default
- CLI grammar is fully word-based (no flags); auth prompts bypass completion/history, unrelated here

## Development Approach
- **Testing approach**: Regular (code first, then tests in the same task)
- Before Task 1: create GitHub issue (English) in teremo4ek/rust_ex describing this feature, branch `feature/<issue>-cli-stats-usd-month-year` from main
- Complete each task fully before the next; `cargo clippy` + `cargo test` green before declaring a task done
- No comments unless WHY is non-obvious; no docstrings; early returns; reuse `AppError::BadRequest`, no new variants
- `stats` stays read-only: no `convert_to_usd` call from CLI stats — NULL `amount_usd` rows retry on the next upload by existing design
- Money is `rust_decimal::Decimal`; USD selection reads `e.amount_usd` (`Option<Decimal>`); rows without it are excluded from Usd aggregates and surfaced by a caption, never silently zeroed

## Testing Strategy
- **Unit** (`analytics_service::tests`): month/year period keys; Usd aggregation excluding NULL rows across summary/category/account/timeline; percentages from the Usd total
- **Unit** (`commands::tests`): parser — `native` at any position, duplicate error, month/year after timeline, bare-word errors, new defaults; execute — Usd sums via `usd_conversion::seed_usd_rate`, native sums, excluded caption with an unconverted (EUR) row, mixed-currency warning, timeline month default
- **Integration** (`tests/analytics_tests.rs`): wire behavior unchanged for existing endpoints; new cases `group_by=month`, `group_by=year`, unknown `group_by` → 400, omitted `group_by` → day keys (web default stays Day)
- **E2E** (`tests/cli_tests.rs`): scripted sessions against the real binary with `seed_fixture_rates` (offline, no network) checking USD captions/sums, `native`, month default, year grouping
- Flag-sensitive rendering tests serialize through `style::lock_style()`

## Progress Tracking
- Mark completed items with `[x]` immediately when done
- Add newly discovered tasks with ➕ prefix, blockers with ⚠️ prefix
- Update this plan if implementation deviates from scope

## Solution Overview
- New `pub enum AmountKind { Native, Usd }` and `pub enum GroupBy { Day, Week, Month, Year }` in `analytics_service`; every aggregation fn takes `kind` (timeline also takes `GroupBy`); `summary_usd` is deleted (absorbed by `summary(&expenses, kind)`)
- Single private amount selector per row: `Native → Some(e.amount)`, `Usd → e.amount_usd`; `None` rows drop out of Usd aggregates; `by_category` percentages divide by the same selection's total, so Usd shares come from the USD total
- Period keys: day `2026-04-22` (`date.to_string()`), week unchanged (`monday - sunday` range), month `2026-04` (`{}-{:02}`), year `2026` — lexicographic sort of ISO-shaped keys stays correct within a granularity
- CLI grammar: `stats [view] [native] [from <date>] [to <date>]`, `stats timeline [day|week|month|year] [native] [from|to]`; `kind` defaults to `Usd`; `native` is a positional modifier accepted anywhere in the stats args (like `from`/`to`), duplicate → BadRequest; timeline period defaults to `Month` in the CLI (web default stays `Day`)
- Captions above the rendered tables: Usd → `All amounts in USD`, plus ` (N expenses excluded, no USD amount)` when any `amount_usd` is NULL; Native → `Mixed currencies (BYN, USD): native sums are not comparable` only when the selection has more than one distinct currency
- Web: `group_by` parsed through `GroupBy::parse` → unknown value is a 400 BadRequest (was a silent day fallback); endpoint semantics otherwise unchanged (summary USD + `convert_to_usd`, category/account/timeline native)

## Technical Details
- `GroupBy::parse(s: &str) -> Option<GroupBy>` maps `day|week|month|year`; used by both the web handler (query string, `None` → BadRequest) and the CLI token loop (peek: parseable word consumed, else default `Month`)
- `Command::Stats { view, kind, from, to }` — `kind: AmountKind`; the CLI-local `GroupBy` enum is deleted, `StatsView::Timeline { group_by: GroupBy }` stores the service enum
- Bare `day`/`week`/`month`/`year` outside the timeline position → `'month' is only valid right after 'timeline'` (existing error shape extended to the two new words)
- Caption placement: after the empty-selection early return, one line above the first rendered table, then a blank line; applies to the no-view overview (summary + categories) as well
- `render_help`: timeline row becomes `stats timeline [day|week|month|year] [from <date>] [to <date>]` (62 chars, the new longest row) — pad column width 51 → 62; add footnote line `Amounts are in USD; add 'native' for original currencies.` under the dates line
- `STATS_WORDS` += `month`, `year`, `native`
- Mixed-currency list in the Native warning: distinct currencies of the selection, sorted, joined with `, ` — deterministic for tests
- E2E USD numbers: seed `nbrb_rates` for every distinct fixture date (`seed_fixture_rates`) before spawning the binary; the session's `upload` then converts offline from cache

## What Goes Where
- **Implementation Steps** (`[ ]` checkboxes): code changes and tests in this codebase, in dependency order (service + web + call sites → CLI grammar + execute → help/e2e → acceptance → docs)
- **Post-Completion** (no checkboxes): manual TTY smoke run, CI green on the PR, PR review/merge via the normal workflow

## Implementation Steps

### Task 1: AmountKind/GroupBy enums, unified aggregation, all call sites

**Files:**
- Modify: `src/common/services/analytics_service.rs`
- Modify: `src/web/handlers/analytics.rs`
- Modify: `src/cli/commands.rs` (mechanical call-site updates only)
- Modify: `tests/analytics_tests.rs`

`cargo test --lib` compiles the whole crate (`lib.rs` exposes `cli` and `web`), so the signature changes and every call site land together in this task.

- [x] add `pub enum AmountKind { Native, Usd }` and `pub enum GroupBy { Day, Week, Month, Year }` (derive `Debug, Clone, Copy, PartialEq, Eq`) plus `pub fn GroupBy::parse(&str) -> Option<GroupBy>` for `day|week|month|year`
- [x] add a private per-row amount selector (`Native → Some(e.amount)`, `Usd → e.amount_usd`); refactor `summary(&[Expense], kind)` to absorb `summary_usd` and delete `summary_usd`
- [x] refactor `by_category(&[Expense], kind)` and `by_account(&[Expense], kind)` to aggregate through the selector (NULL rows excluded in Usd; percentages from the selected total)
- [x] refactor `timeline(&[Expense], GroupBy, kind)`; month key `format!("{}-{:02}", date.year(), date.month())`, year key `date.year().to_string()`
- [x] web handlers: `summary` keeps `convert_to_usd`, calls `summary(&expenses, AmountKind::Usd)`; `by_category`/`by_account` pass `AmountKind::Native` (wire behavior unchanged); `timeline` parses `group_by` via `GroupBy::parse` — unknown value → `BadRequest` (was a silent day fallback), missing → `GroupBy::Day`
- [x] CLI call sites in `commands.rs` pass `AmountKind::Native` and map the local `GroupBy` to the service enum (behavior unchanged; grammar and execute work follows in Task 2)
- [x] update existing unit tests to the new signatures (`summary_usd` test becomes `summary(Usd)`; `timeline("day")` becomes `GroupBy::Day`) and `tests/analytics_tests.rs` for unchanged wire behavior
- [x] new unit tests: month/year grouping keys; Usd aggregation excludes NULL rows for summary/category/account/timeline; category percentage computed from the Usd total
- [x] new integration tests: `group_by=month` and `group_by=year` period keys; unknown `group_by` → 400; omitted `group_by` → day keys (web default deliberately diverges from the CLI's Month)
- [x] run `cargo test` — green before Task 2

### Task 2: CLI grammar and execute — native modifier, month/year words, USD captions

**Files:**
- Modify: `src/cli/commands.rs`
- Modify: `src/cli/line_io.rs`
- Modify: `src/cli/session.rs` (only if a stats-output assertion changes)

Grammar and execute share one file, so both land in this task; the tree stays green because Task 1 already made the service calls kind-aware.

- [x] `Command::Stats` gains `kind: AmountKind` (default `AmountKind::Usd`); delete the CLI-local `GroupBy` enum and use the service one in `StatsView::Timeline`; extend the `execute` destructure to `view, kind, from, to` and the `GroupBy` match with Month/Year arms in the same task
- [x] parse `native` as a positional modifier anywhere in the stats args; duplicate → `BadRequest("duplicate 'native'")`
- [x] timeline period: peek the next token through `GroupBy::parse` (consume when parseable), otherwise default `GroupBy::Month`; bare `day`/`week`/`month`/`year` outside the timeline position → the existing "only valid right after 'timeline'" error
- [x] `execute` Stats: read-only — no `convert_to_usd`; pass `kind` to `summary`/`by_category`/`by_account`/`timeline` and the no-view overview composition
- [x] Usd caption above the tables: `All amounts in USD`, or `All amounts in USD (N expenses excluded, no USD amount)` when any `amount_usd` is NULL (N = NULL rows in the selection); Native caption: `Mixed currencies (BYN, USD): native sums are not comparable` (distinct currencies sorted, comma-joined) only when the selection has more than one distinct currency
- [x] extend `STATS_WORDS` with `month`, `year`, `native`
- [x] rework the existing execute stats tests (`test_execute_stats_overview`, `test_execute_stats_date_filter`): they assert native BYN sums with no rates seeded and break under the USD default — keep their assertions via `stats native`
- [x] new execute unit tests, offline recipe: `usd_conversion::seed_usd_rate` for every fixture date → `expense_service::import_csv` → `usd_conversion::convert_to_usd` (`import_csv` alone does NOT convert — only `import_bytes` does). Cases: Usd sums + caption; native sums; excluded caption with an unconverted EUR row; mixed-currency warning; `stats timeline` defaults to month keys
- [x] parser tests: `native` at start/middle/end of args, duplicate `native` error, month/year after timeline, bare month/year errors, defaults (`timeline` → `Month`, kind → `Usd`) folded into existing default tests
- [x] check `session.rs` stats tests (`test_register_upload_stats` asserts no sums — expected green; adjust only if something else breaks)
- [x] run `cargo test` — green before Task 3

### Task 3: Help rendering and CLI e2e tests

**Files:**
- Modify: `src/cli/views.rs`
- Modify: `tests/cli_tests.rs`

- [x] `render_help`: timeline row `stats timeline [day|week|month|year] [from <date>] [to <date>]`, command column width 51 → 62; footnote `Amounts are in USD; add 'native' for original currencies.` under the dates line
- [x] update `test_render_help_matches_legacy_layout` expected text (and any width-pinned help assertions)
- [x] e2e tests (real binary, `seed_fixture_rates` before run, offline): `stats` shows USD sums + `All amounts in USD` caption (fixture has one EUR row → the excluded-count caption appears); `stats native` shows native sums + mixed-currencies warning (fixture mixes BYN/EUR/USD); `stats timeline` defaults to month keys; `stats timeline year` groups by year
- [x] run `cargo test` — green before Task 4

### Task 4: Verify acceptance criteria
- [x] verify all Overview requirements: USD default, `native` opt-in, month/year timeline grouping, month CLI default, web month/year + 400 on unknown `group_by`
- [x] verify edge cases: empty-selection message unchanged; NULL `amount_usd` rows excluded and captioned; mixed-currency warning; bare period words rejected; duplicate `native` rejected
- [x] run `cargo clippy` and full `cargo test`; receipt ⚙ tests with local `pdftotext`
- [x] verify no schema/migration changes and no `query!` macro drift

### Task 5: [Final] Update documentation
- [x] update CLAUDE.md CLI Mode section: `stats [summary|category|account|timeline [day|week|month|year]] [native] [from <date>] [to <date>]`, USD default + `native`, timeline month default; add a Gotcha if the NULL-exclusion/caption behavior warrants one
- [x] update README.md: timeline endpoint row "Daily or weekly" → day/week/month/year (~line 46), `group_by` parameter docs + unknown value → 400 (~line 48), CLI Mode table row `stats timeline [day\|week]` → `[day\|week\|month\|year]` + USD-default note (~line 168)
- [x] move this plan to `docs/plans/completed/` (deferred to orchestrator: move-plan.sh runs after review phases)

## Post-Completion
*Items requiring manual intervention or external systems — informational only*

**Manual verification:**
- Interactive TTY session (`cargo run -- cli`): captions, colors, Tab completion of `native`/`month`/`year`, timeline month default rendering
- USD figures against a known NBRB rate on a real upload

**External system updates:**
- CI green on the feature PR; review and merge via the normal PR workflow (never merge your own PR)
