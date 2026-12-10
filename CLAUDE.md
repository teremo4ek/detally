# CLAUDE.md

Guidance for Claude Code: only what the code and `README.md` don't already say — hidden constraints, traps, conventions. Endpoints, CLI usage, CSV format, receipt matching, and USD conversion are documented in `README.md` and are not repeated here.

# Build & Test

- Build: `cargo build`; lint: `cargo clippy`; test all: `cargo test`
- Narrow a run: unit only `--lib`, integration only `--tests`, one file `--test <file>`, one test by substring `cargo test <name>`
- Run server: `cargo run`; run CLI: `cargo run -- cli`

Always run `cargo clippy` and `cargo test` before reporting work as done.

# Workflow

- One GitHub issue per task (English), created first; then a `feature/<issue#>-<slug>` branch off `main` and a PR. Docs-only tweaks may go straight to `main` when asked
- Commit messages in English, imperative mood
- Plans live in `docs/plans/` (finished ones move to `completed/`) and design docs in `docs/superpowers/specs/`; both are committed

# Code Style

- No comments unless the WHY is non-obvious (hidden constraint, workaround, surprising behavior)
- No docstrings or multi-line comment blocks
- No backwards-compatibility shims or unused code — delete it; no `_`-prefixed "just in case" variables
- No `#[allow(dead_code)]` in `src/`; the only sanctioned use is shared helpers in `tests/common/mod.rs`, which each test crate includes but doesn't fully use
- Prefer early return / `?` operator over nesting

# Database

- Production holds real user data. Never delete, wipe, or recreate an application database
- Every schema change is a new numbered file in `migrations/`, written to be safe on a populated database — nothing destructive unless explicitly asked
- Never edit an existing migration: sqlx checksums applied migrations and the app refuses to start on a mismatch. Migrations are embedded at compile time (a rebuild picks up new files) and run at startup of both the server and the CLI, so pointing any build at a database migrates it

# Architecture

- Errors go through `AppError` (`src/common/error.rs`): add new variants there, never return raw library errors from handlers
- Registration is CLI-only by design — a 404-guard test pins the absence of a web register endpoint
- Every import (web upload, URL import, CLI `upload`) goes through `expense_service::import_bytes`, which sniffs content in a fixed order: `%PDF-`, then HTML, else Monefy CSV. Keep it dependency-free: PDF text comes from external `pdftotext`, HTML `<pre>` extraction is hand-rolled
- `helpers::http::fetch_bytes` follows redirects by hand because the shared HTTP client has auto-redirects off — every hop must re-pass the private-address check
- `usd_conversion::convert_to_usd` must stay outside transactions: it awaits NBRB over HTTP, and a SQLite write tx held across that deadlocks concurrent uploads. The web `summary` handler runs it on every request (known tradeoff, see `docs/code-review-findings.md`); CLI `stats` is read-only and never converts
- Web UI lives in `static/` and is embedded into the binary with `include_str!` — a change needs a rebuild, not just a refresh. No bundler: `package.json` only carries `@playwright/test` (browser setup: `docs/playwright-browsers.md`)

# Testing

- Unit tests go in `#[cfg(test)] mod tests` in the same file
- Stay offline: `import_csv` alone never converts, so USD assertions need seeded `nbrb_rates` (`common::seed_fixture_rates` / `seed_rate` in `tests/common/mod.rs`; in-crate `usd_conversion::seed_usd_rates` / `seed_usd_rate`) or a fetcher injected into `usd_conversion::convert`. CLI tests open the temp DB with `db::connect` before spawning
- `cargo test` is fully offline. The live tests in `helpers/nbrb.rs` are `#[ignore]`d — run them with `cargo test --lib nbrb -- --ignored` when touching NBRB code or when BYN stops converting. Their failure is the API or network (ECONNRESET happens), not a regression. The stubbed tests replay recorded responses, so only the live run detects an NBRB API change
- CLI tests spawn the real binary with a unique temp DB each (`Command::env("DATABASE_URL", …)`) — safe because dotenvy never overrides preset vars
- Fixtures in `tests/fixtures/`: fixture УИs (`…A1`–`…A4`) differ from the УИs embedded in unit-test consts, so DB tests never collide on `(user_id, fiscal_id)`. Anything that uploads `check.pdf`/`check2.pdf` needs `pdftotext` on PATH; HTML receipt tests and URL tests (validation only) need neither `pdftotext` nor network

# Debug Mode

- Debug builds only (`#[cfg(debug_assertions)]`, `src/common/debug_setup.rs`), used by server startup and the CLI: seeds `debug@example.com` / `debug123` idempotently; deterministic token printed on startup; debug JWT secret overrides `.env` `JWT_SECRET`
- Never point a debug build at a database with real data: it inserts a known-password user and signs tokens with a secret that is public in the source
- Server logs default to ERROR only — set `RUST_LOG=info` to see the startup line and the debug banner; the CLI has no logging

# CLI Mode

- All session I/O goes through the `LineIo` trait (`src/cli/line_io.rs`): `PlainLineIo` (pipes and tests) or `EditorLineIo` (rustyline)
- The editor is picked only when both stdin and stdout are TTYs (`should_use_editor`) — rustyline's own pipe fallback doesn't print prompts, so this gate keeps scripted runs and tests byte-stable
- `PlainLineIo` uses the trait defaults for `read_password` and `read_auth_line` (ordinary line reads), so scripted login/register output stays byte-identical; in TTY mode auth prompts go through a helper-free editor, so completion and history never leak into auth answers
- Ctrl-C / Ctrl-D at any prompt exits cleanly (`AuthFlow::Exit`) — except the rpassword prompt, where Ctrl-C kills the process (rpassword re-raises SIGINT)
- Colors (`src/cli/style.rs`): one `AtomicBool` gate set at startup (stdout TTY, no `NO_COLOR`, `TERM != dumb`). Pad cells first (`{:<14}`), then wrap with `style::*` — ANSI bytes break alignment. Flag-sensitive tests serialize via `style::lock_style()`

# Gotchas

- Monefy CSV: duplicate "currency" headers break serde — parse `StringRecord` by index (0=date, 1=account, 2=category, 3=amount, 4=currency, 5=converted, 6=currency dup, 7=description) with `.flexible(true)` (empty trailing rows)
- `Account` is `snake_case` in JSON ("Payment_card") but the DB stores the display form ("Payment card")
- sqlx 0.8 lacks rust_decimal for SQLite: amounts are TEXT (`Decimal::to_string()` on write, parse on read). Never `SUM(amount)` in SQL (TEXT→REAL float drift) — aggregate Decimals in Rust (`analytics_service`). `dec!()` needs the `macros` feature
- Sort by `rowid` (insertion order), never by `id` — UUIDs would randomize it. Dates are ISO TEXT; bind `NaiveDate` directly
- `sqlite::memory:` is private per connection: pools need `max_connections(1)` and no `idle_timeout`/`max_lifetime`; `foreign_keys` is per-connection. Always build pools through `db::connect` — never a one-off PRAGMA
- NBRB has a rate for every calendar date (no walk-back fallback); `Decimal / 0` panics — conversion guards `rate > 0`; a corrupt cached rate refetches and overwrites (`INSERT OR REPLACE`)
- Receipt matching SQL uses `NOT EXISTS (… r.expense_id = expenses.id)`, never `id NOT IN (…)` — NULL pending receipts make `NOT IN` match nothing
- УИ line: `УИ: <hex>` (Euroopt) or `УИ <hex>` (Соседи) — try both `strip_prefix` forms on the trimmed line; missing УИ → BadRequest (can't dedup)
- Receipt date: a date+time pair beats any bare date (promo footers `с dd.mm.yyyy по …` must not hijack it); discount labels `скидка`/`скидка=`/`скидка:` normalize to `-abs`
- Price multipliers: Cyrillic `х`/`Х` or Latin `x`/`X`, Соседи `*` — strip via `strip_prefix`, never byte slicing (`&s[1..]` panics on 2-byte Cyrillic)
- Card-payment detection is case-insensitive `contains("картой")`
- HTML: `looks_like_html` matches a leading `<!doctype`/`<html` or a `<pre` + delimiter byte anywhere — the delimiter rule keeps `<premium` in CSV text out of the HTML branch. Lowercase tags with `to_ascii_lowercase` (byte offsets preserved; Unicode `to_lowercase` can change length); `<` opens a tag only before an ASCII letter/`/`/`!`; the tag-end scan skips `>` inside quoted attributes
- `pdftotext` and argon2 run synchronously in async handlers (accepted tradeoff); broken stdin pipe → BadRequest, missing poppler → Internal
