# Spending Stats — Frontend (Statistics tab in the SPA)

## Overview
A second tab "Statistics" in the existing vanilla-JS SPA: a hand-rolled SVG donut showing where money went (products from receipts + categories from non-receipt transactions) and a top-10 products list with bars. Zero new JS dependencies (hard constraint). Consumes the finished API from `20261116-spending-stats-backend.md` — start only after that plan's PR is merged.

API contract (built by the backend plan):
```
GET /api/analytics/spending?from=&to=
{ "total_expense": "482.50", "receipt_amount": "312.80",
  "segments": [{"label":"МОЛОКО","amount":"42.10","source":"product","count":7}, …],
  "top_products": [{"label":"МОЛОКО","amount":"42.10","count":7,"avg_price":"6.01"}] }
```

## Context (from discovery)
- `static/index.html` (155 lines) — auth section, `#app` with topbar, toolbar (`#filters` + `#import-box`), summary cards, table, pager, details/edit dialog; `.tabs` styling exists in the auth card
- `static/app.js` (458 lines) — vanilla JS, zero deps: auth flow, token, `loadExpenses()` on filter change, import panel, details modal
- `static/style.css` (140 lines) — card/toolbar/btn design system, indigo accent `#4f46e5`
- `src/web/routes.rs` serves `static/*` via `include_str!` — **frontend changes need a rebuild, not just a refresh** (same as the migration gotcha)
- `package.json` — `@playwright/test ^1.65.1` installed; **no playwright config or specs exist yet** (this plan adds them)
- Debug builds seed `debug@example.com` / `debug123` — usable by e2e specs
- All UI strings in English

## Development Approach
- **Testing approach**: Regular (code first); each UI task extends the Playwright spec in the same task — the spec is the frontend test suite
- Before Task 2: create GitHub issue (English) in teremo4ek/rust_ex, branch `feature/<issue>-spending-stats-frontend` from main
- Consult the `dataviz` skill **before writing any chart code** (Task 4): categorical palette, donut/legend/tooltip rules
- Keep `app.js` organized: stats view logic in clearly named functions; no framework, no modules build — same single-file style as today
- `cargo clippy` + `cargo test` still green (backend untouched, but verify — cheap)

## Testing Strategy
- **e2e tests** (Playwright, new): `e2e/stats.spec.js` grows task by task — tab switch, empty state, donut SVG present, legend rows, top products rows
- Playwright config boots the debug server via `webServer` (`cargo run` with a temp `DATABASE_URL`), logs in as `debug@example.com` / `debug123`, seeds data by importing fixtures through the running server's API (reuse the Import panel or direct fetch with the token)
- Backend regression: `cargo test` unaffected; run once at the end
- chromium for `@playwright/test` 1.65.1 is already downloaded (`docs/playwright-browsers.md`) — no `playwright install` needed

## Progress Tracking
- Mark completed items with `[x]` immediately when done
- Add newly discovered tasks with ➕ prefix; blockers with ⚠️ prefix
- Update this plan if scope changes

## Solution Overview
Single-page app gains a view switcher; the filter toolbar is shared state between tabs (period applies to both). One `fetch('/api/analytics/spending')` per tab activation / period change renders both widgets.

Layout: two cards in a row — donut card (~55%) left, top products right; stack vertically on mobile. Above the donut: `Total 482.50 BYN · 65% itemized` (second number = `receipt_amount / total_expense`, hidden when `receipt_amount` is 0).

**Donut** (hand-rolled SVG): `<circle>` + `stroke-dasharray` segments in descending order, total amount in the center. Categorical palette sized for the 14-segment maximum (8 products + 4 categories + 2 buckets), derived from the indigo accent (exact ramp per dataviz skill). Legend beside the donut: color dot, label, amount, display % (computed client-side from amounts — no percentage field in the API). Hover on a segment **or** its legend row highlights the pair (segment stroke thickens, others dim) + small absolutely-positioned tooltip: label, BYN, %, `×count`.

**Top products**: 10 rows — rank, name, `×count`, thin horizontal bar (length = share of the max), amount right-aligned; tooltip adds `avg N per purchase`.

**Empty states**: no expenses in period → `No expenses in the selected period` (both widgets); expenses but `receipt_amount == 0` → donut renders categories alone, products card shows `No receipts in this period`.

## Technical Details
- Toolbar on Statistics tab: hide `#search`/`#search-toggle` and `#import-box`; keep date inputs + month arrows + Apply. Filters live in the DOM inputs (`filterParams()` reads `#from`/`#to`/`#search`) — keep reading them directly, do not introduce a duplicate state object. Clear the description query when switching to Statistics (same as `hideSearch()` does), otherwise the hidden box would silently keep filtering stats
- Tab switcher in the topbar (`Transactions | Statistics`), styled after the auth `.tabs`; active tab state persists only in memory (no routing/URL changes — YAGNI)
- Fetch errors reuse the `#message` banner helper; amounts rendered as-is from API strings (no client-side money math beyond the coverage ratio and display %)
- SVG built via `document.createElementNS`; tooltip is a single reused `<div>` positioned on `mousemove`
- Percent display: `Math.round(amount / total_expense * 100)` — display-only rounding, acceptable in float
- Playwright `webServer`: `cargo run` (debug), env `PORT=<fixed>` (port comes only from PORT) + `DATABASE_URL=<temp file>`, `timeout` ≥ 300s, `reuseExistingServer: true`; `JWT_SECRET` is inert in debug builds — skip it; `workers: 1` (one shared DB); global setup logs in and stashes `browserContext` storage state if simpler than per-test login — implementer's choice, keep it minimal

## What Goes Where
- **Implementation Steps** (`[ ]` checkboxes): tab UI, fetch, widgets, specs, docs
- **Post-Completion** (no checkboxes): manual visual pass in a browser, PR merge

## Implementation Steps

### Task 1: Setup — issue and branch
- [ ] confirm the backend plan's PR is merged and `GET /api/analytics/spending` answers on main
- [ ] create GitHub issue in teremo4ek/rust_ex (English): "Statistics tab with hybrid spending donut and top products"
- [ ] branch `feature/<issue>-spending-stats-frontend` from main

### Task 2: Tab switcher + shared toolbar adaptation

**Files:**
- Modify: `static/index.html`
- Modify: `static/app.js`
- Modify: `static/style.css`

- [ ] add `Transactions | Statistics` switcher to the topbar (`.tabs` styling), `#stats-view` section (initially with placeholder heading) alongside the existing transactions elements
- [ ] view toggle in `app.js`: swap visible sections; on Statistics hide `#search`, `#search-toggle`, `#import-box`; on Transactions restore them
- [ ] switching tabs preserves the period filters (date inputs untouched) but clears the description query on entering Statistics; period controls usable on both tabs
- [ ] manual check via `cargo run` (remember: static files are `include_str!`-embedded → rebuild to see changes)
- [ ] run `cargo test` (sanity, no backend changes)

### Task 3: Playwright scaffolding + tab smoke

**Files:**
- Create: `playwright.config.js`
- Create: `e2e/stats.spec.js`

- [ ] `playwright.config.js`: `webServer` = `cargo run` with env `PORT` (server reads its port only from `PORT`) and a temp `DATABASE_URL`; `webServer.timeout` ≥ 300s for the cold cargo build; `reuseExistingServer: true`; baseURL from the same port; no `JWT_SECRET` (debug builds override it)
- [ ] spec: login the seeded debug user (`debug@example.com`/`debug123`) — one server + one shared DB means no per-test email collisions; set `workers: 1`; assert both tabs visible, switch to Statistics, stats section visible and table hidden
- [ ] run `npx playwright test` — green before Task 4

### Task 4: Fetch + donut + legend + tooltip

**Files:**
- Modify: `static/index.html`
- Modify: `static/app.js`
- Modify: `static/style.css`
- Modify: `e2e/stats.spec.js`

- [ ] consult the `dataviz` skill; pick the categorical palette derived from `#4f46e5`, sized for 14 segments
- [ ] `loadSpending()`: single fetch on tab activation and on Apply/period change while Statistics is active; error path → `#message` banner
- [ ] render the `Total … BYN · N% itemized` line (hide the ratio when `receipt_amount` is 0)
- [ ] render SVG donut (`stroke-dasharray` circles, descending order, total in center) + legend (dot, label, amount, display %) from `segments`
- [ ] hover sync segment ↔ legend row + shared tooltip div (label, BYN, %, ×count)
- [ ] empty states: no expenses → message; no receipts → categories-only donut
- [ ] extend spec: seed expenses (import `monefy.csv` via API with the token — its rows are April 2026, so set from/to to 2026-04) → donut `svg circle` present, legend rows > 0; empty-state text asserted with an out-of-range window (e.g. 2020-01)
- [ ] run `npx playwright test` — green before Task 5

### Task 5: Top products card

**Files:**
- Modify: `static/index.html`
- Modify: `static/app.js`
- Modify: `static/style.css`
- Modify: `e2e/stats.spec.js`

- [ ] render 10 rows: rank, name, `×count`, bar scaled to max amount, amount right-aligned; tooltip adds `avg … per purchase`
- [ ] `No receipts in this period` state when `top_products` is empty but expenses exist
- [ ] extend spec: seed via API — upload `check3.html` receipt AND import a CSV row matching it (`09/15/2026`, `-13.76` BYN, Payment card) so the receipt attaches (a pending receipt contributes nothing to `/spending`); set the period to September 2026; assert a product row appears with `×count` and a bar element
- [ ] run `npx playwright test` — green before Task 6

### Task 6: Verify acceptance criteria
- [ ] mobile width (~400px): cards stack, no horizontal scroll, donut legible
- [ ] hover pairs work in both directions (segment → legend, legend → segment)
- [ ] `cargo clippy` + `cargo test` + `npx playwright test` all green
- [ ] verify no new JS dependencies were added (`package.json` untouched)

### Task 7: [Final] Documentation and wrap-up
- [ ] update CLAUDE.md CLI/Web sections only if the tab changes documented behavior (likely just: Statistics tab exists in the web UI)
- [ ] push branch, open PR referencing the issue
- [ ] after PR merge, `mkdir -p docs/plans/completed` and move this plan there

## Post-Completion
**Manual verification:**
- visual pass in a real browser with imported history: palette, hover states, tooltip positioning, empty states, mobile stacking
- coverage line sanity: `receipt_amount / total_expense` matches manual SQL on the dev DB

**External system updates:**
- PR merge into main
