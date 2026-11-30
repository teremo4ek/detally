# CLI-only Registration

## Overview
Web registration is fully removed: the `POST /api/auth/register` endpoint and the Register tab in the SPA are deleted. New accounts can be created only through the CLI (`cargo run -- cli` → `2) Register`), which is a local-only operation requiring `DATABASE_URL`/`.env` on the host — that local gate is the protection. Web users see a login-only auth card. No schema changes, no new `AppError` variants, CLI code untouched.

## Context (from discovery)
- `src/web/routes.rs:61` — the register route; no router fallback exists, so removal yields a plain axum 404
- `src/web/handlers/auth.rs:11` — `register` handler (also imports `StatusCode`, `RegisterRequest`; `login` at :35 stays)
- `src/common/models/dto.rs` — `RegisterRequest` stays (CLI uses it); no `#[cfg(test)]` module exists there yet
- `src/common/services/auth_service.rs:141` — existing `#[cfg(test)] mod tests`; unit-test AppState pattern is `AppState::from_config(&config).await.unwrap()` (`expense_service.rs:632`)
- `src/cli/session.rs:146` — CLI `register_flow` already validates input and calls `auth_service::register`; zero CLI changes
- `tests/common/mod.rs:56` — `register_and_login(&Router)` registers via HTTP; `create_test_app_with_state()` (line 19) already returns `(Router, AppState)`
- `tests/auth_tests.rs` — 4 HTTP register tests to relocate; 21 `register_and_login` call sites across `auth_tests.rs`, `expenses_tests.rs`, `analytics_tests.rs`
- `static/index.html:15-18` — `.tabs` block in the auth card; `static/app.js:54-60` `setMode()`, `:197-198` tab listeners, `:206` mode-dependent path; `state.mode` in state init
- `static/style.css` — `.tabs`/`.tab` styles **stay**: the spending-stats-frontend plan reuses them for the Statistics tab
- `README.md:27,132-133,196` — register mentions to update
- Static assets are `include_str!`-embedded — UI changes need a rebuild to verify in browser

## Development Approach
- **Testing approach**: Regular (code first, then tests in the same task)
- Before Task 1: create GitHub issue (English) in teremo4ek/rust_ex describing this change, branch `feature/<issue>-cli-only-registration` from main
- Complete each task fully before moving to the next; `cargo clippy` + `cargo test` green before declaring a task done
- No comments unless WHY is non-obvious; no docstrings; early returns; no new deps

## Testing Strategy
- **Unit tests**: duplicate-email `Conflict` in `auth_service::tests` (memory-pool state); `RegisterRequest` validation cases in a new `dto.rs` test module
- **Integration tests**: `register_and_login(&AppState)` calls the service directly; 404-guard test asserts `POST /api/auth/register` is gone
- **CLI tests**: existing register-flow tests (`test_register_stats_exit` etc.) already cover the end-to-end registration path — untouched
- No Playwright suite exists yet (spending-stats plans add it later); UI is verified manually

## Progress Tracking
- Mark completed items with `[x]` immediately when done
- Add newly discovered tasks with ➕ prefix; blockers with ⚠️ prefix
- Update this plan if scope changes

## Solution Overview
Full removal over blocking (decided in brainstorm): the endpoint dies at the router level, so it cannot be re-enabled by accident or by bypassing the UI. Registration behavior keeps test coverage at the service layer (where the CLI also calls it), and a 404-guard integration test pins the endpoint's absence. The auth card collapses to a single Sign in form; `setMode`/`state.mode` branching disappears from `app.js`.

## Technical Details
- `register_and_login` new shape: takes `&AppState`, calls `auth_service::register(state, "test@example.com", "password123", &state.jwt_secret, state.jwt_expires_in)`, returns `(token, user.id)` — same signature as before for callers
- 404-guard: oneshot `POST /api/auth/register` → `StatusCode::NOT_FOUND` (no router fallback exists, axum default applies)
- `app.js` after removal: submit handler posts to a constant `/api/auth/login`; `#auth-submit` label and `#password` autocomplete are static in HTML (already `current-password` in `index.html`)
- Task 1 lands before Task 2 so the suite is never red: tests stop using the endpoint while it still exists

## Implementation Steps

### Task 1: Migrate test suite off the HTTP register endpoint

**Files:**
- Modify: `tests/common/mod.rs`
- Modify: `tests/auth_tests.rs`
- Modify: `tests/expenses_tests.rs`
- Modify: `tests/analytics_tests.rs`
- Modify: `src/common/services/auth_service.rs`
- Modify: `src/common/models/dto.rs`

- [x] rewrite `register_and_login` to take `&AppState` and call `auth_service::register` directly, returning `(token, user.id)`; in `tests/common/mod.rs` drop now-unused `Body`/`serde_json` imports, add `auth_service`
- [x] switch all 21 call sites in the 3 test files from `create_test_app()` to `create_test_app_with_state()`
- [x] add unit test in `auth_service::tests`: registering the same email twice returns the `Conflict` error variant (state via `AppState::from_config` + `sqlite::memory:`, `#[tokio::test]`)
- [x] add `#[cfg(test)] mod tests` in `dto.rs`: invalid email and short password make `RegisterRequest::validate()` return `Err`
- [x] delete the 4 HTTP register tests from `auth_tests.rs` (`test_register`, `test_register_duplicate_email`, `test_register_invalid_email`, `test_register_short_password`)
- [x] run `cargo test` — green (endpoint still exists, tests no longer use it)

### Task 2: Remove web register endpoint and UI form

**Files:**
- Modify: `src/web/routes.rs`
- Modify: `src/web/handlers/auth.rs`
- Modify: `static/index.html`
- Modify: `static/app.js`
- Modify: `tests/auth_tests.rs`

- [x] delete the `/api/auth/register` route line from `routes.rs`
- [x] delete the `register` handler and now-unused imports (`StatusCode`, `RegisterRequest`) from `handlers/auth.rs`
- [x] remove the `.tabs` block from the auth card in `index.html` (styles in `style.css` stay)
- [x] remove `setMode`, both tab listeners, and `state.mode` from `app.js`; submit posts to `/api/auth/login` unconditionally
- [x] add 404-guard integration test: `POST /api/auth/register` → `NOT_FOUND`
- [x] run `cargo clippy` + `cargo test` — green
- ➕ `test_update_expense_of_other_user_returns_404` registered its second user via raw HTTP register — migrated to a new `common::register_user(&state, email, password)` helper (`register_and_login` now wraps it)

### Task 3: Verify acceptance criteria
- [x] verify `POST /api/auth/register` returns 404 (oneshot test covers it; spot-check via curl against a running debug server)
- [x] rebuild and check the SPA in a browser: auth card has no tabs, login flow works (static assets are embedded — restart `cargo run`, not just refresh) — verified via served embedded assets over HTTP (no tabs/`setMode`, login 200 as debug user); Playwright MCP unavailable this session, eyeball check pending
- [x] verify CLI register still works end-to-end (covered by `cli_tests`; run them explicitly)
- [x] run full test suite: `cargo test`
- [x] verify no leftover references: `grep -rn "auth/register" src static tests README.md` — only hit is the 404-guard test itself; README cleaned in Task 4

### Task 4: Update documentation
- [x] README: remove the `/api/auth/register` row from the API table, the Register curl example, and adjust the handlers comment (line ~196)
- [x] CLAUDE.md: Auth bullet notes registration is CLI-only (web exposes login only)
- [x] move this plan to `docs/plans/completed/`

## Post-Completion
**Manual verification**
- Browser: login-only auth card renders correctly; existing account logs in; wrong password shows the same error UX as before

**External notes**
- Existing web users are unaffected (login path unchanged)
- New accounts: run the CLI on the host with `.env`/`DATABASE_URL` → `2) Register`
- Debug builds still seed `debug@example.com` — dev/e2e flows unaffected
