# CLAUDE.md

Guidance for Claude Code: only what the code and `README.md` don't already say — hidden constraints, traps, conventions. Endpoints, CLI usage, CSV format, receipt matching, and USD conversion are documented in `README.md` and are not repeated here.

# Build & Test

- Build: `cargo build`; lint: `cargo clippy`; test all: `cargo test`
- Narrow a run: unit only `--lib`, integration only `--tests`, one file `--test <file>`, one test by substring `cargo test <name>`
- Run server: `cargo run`; run CLI: `cargo run -- cli`
- OCR engine for receipt photos (macOS, optional): `swiftc -O tools/detally-ocr/main.swift -o tools/detally-ocr/detally-ocr` — only `live_ocr_*` tests and photo uploads need it

Always run `cargo clippy` and `cargo test` before reporting work as done.

# Workflow

- One GitHub issue per task (English), created first; then a `feature/<issue#>-<slug>` branch off `main` and a PR. Docs-only tweaks may go straight to `main` when asked
- Commit messages in English, imperative mood
- Plans live in `docs/plans/` and design docs in `docs/superpowers/specs/`; both are committed
- A plan counts as closed once its PR is opened: by then it must already be in `docs/plans/completed/` (move it on the branch before opening the PR), and it stays there. A branch that reaches `main` without a PR closes its plan the same way
- Before the move, bring the plan's checkboxes up to date: `[x]` for every step done, a short reason on the ones skipped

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
- Every import (web upload, URL import, CLI `upload`) goes through `expense_service::import_bytes`, which sniffs content in a fixed order: `%PDF-`, then image magic (JPEG, PNG, HEIC, WebP), then HTML, else Monefy CSV. Keep it dependency-free: PDF text comes from external `pdftotext`, HTML `<pre>` extraction is hand-rolled, photo text from the OCR engine. All three end in `receipt_service::import_receipt_text`
- Receipt photos are read by the OCR engine at `tools/detally-ocr/detally-ocr` (Swift + macOS Vision). Project tooling stays inside the project folder: no system installs, nothing on `PATH` — the path is baked at build time from `CARGO_MANIFEST_DIR` (`OCR_PROGRAM`); `pdftotext` is the pre-existing exception, not a template. The engine contract is neutral (image on stdin, text lines on stdout followed by one `QR <payload>` line per single-line decoded QR code, failure = non-zero exit + stderr), so another OS drops its own executable at the same path — keep platform-specific code out of Rust. The engine must read stdin to EOF before writing more than a pipe buffer: `run_text_extractor` sends the whole input first and drains stdout/stderr only afterwards, so a chatty engine deadlocks the upload
- `helpers::http::fetch_bytes` follows redirects by hand because the shared HTTP client has auto-redirects off — every hop must re-pass the private-address check
- `usd_conversion::convert_to_usd` must stay outside transactions: it awaits NBRB over HTTP, and a SQLite write tx held across that deadlocks concurrent uploads. The web `summary` handler runs it on every request (known tradeoff, see `docs/code-review-findings.md`); CLI `stats` is read-only and never converts
- Web UI lives in `static/` and is embedded into the binary with `include_str!` — a change needs a rebuild, not just a refresh. No bundler: `package.json` only carries `@playwright/test` (browser setup: `docs/playwright-browsers.md`)

# Testing

- Unit tests go in `#[cfg(test)] mod tests` in the same file
- Stay offline: `import_csv` alone never converts, so USD assertions need seeded `nbrb_rates` (`common::seed_fixture_rates` / `seed_rate` in `tests/common/mod.rs`; in-crate `usd_conversion::seed_usd_rates` / `seed_usd_rate`) or a fetcher injected into `usd_conversion::convert`. CLI tests open the temp DB with `db::connect` before spawning
- `cargo test` is fully offline. The live tests in `helpers/nbrb.rs` are `#[ignore]`d — run them with `cargo test --lib nbrb -- --ignored` when touching NBRB code or when BYN stops converting. Their failure is the API or network (ECONNRESET happens), not a regression. The stubbed tests replay recorded responses, so only the live run detects an NBRB API change
- CLI tests spawn the real binary with a unique temp DB each (`Command::env("DATABASE_URL", …)`) — safe because dotenvy never overrides preset vars
- The default run never needs the OCR engine: tests inject a stub closure into the private `expense_service::import_bytes_with` (same seam as `convert_to_usd` → `convert`). The real engine runs only in `live_ocr_*` tests — `cargo test ocr -- --ignored` (macOS, engine built). `check_photo_rotated.jpg` pins the EXIF orientation handling. `check5.HEIC`/`check6.jpg` in `tests/fixtures` are gitignored real receipts (personal data, public repo): local checks only, and their recognized text never goes into committed files. `live_ocr_real_photos_parse` runs over every `check<digits>.*` image sitting in `tests/fixtures` (run with `-- --ignored --nocapture` to inspect parsed summaries locally; passes silently when none exist)
- Fixtures in `tests/fixtures/`: fixture УИs (`…A1`–`…A5`) differ from the УИs embedded in unit-test consts, so DB tests never collide on `(user_id, fiscal_id)`. Anything that uploads `check.pdf`/`check2.pdf` needs `pdftotext` on PATH; `check_photo.png`/`check_photo_rotated.jpg`/`multiline_photo.png`/`blank.png` need the built OCR engine; HTML receipt tests, `multiline_receipt.txt`, and URL tests (validation only) need neither
- `check_photo.png` is the `check.pdf` text rendered by ImageMagick, not the PDF rendered: at the PDF's tight line spacing Vision merges each item name with its price line. Regenerate with `pdftotext -layout tests/fixtures/check.pdf - | sed 's/[[:space:]]*$//' | magick -background white -fill black -font /System/Library/Fonts/Menlo.ttc -pointsize 28 -interline-spacing 12 label:@- -bordercolor white -border 40 tests/fixtures/check_photo.png` (the brew ImageMagick has no font list, hence the font file)
- `check_photo_rotated.jpg` is that image turned 90° counter-clockwise with a 36-byte EXIF APP1 segment (orientation 6) spliced in after the SOI. ImageMagick cannot write the tag (`-orient`, `-set exif:Orientation` come out Undefined), hence the splice: `magick tests/fixtures/check_photo.png -rotate -90 -strip -quality 85 stored.jpg`, then `printf '\xff\xd8\xff\xe1\x00\x22Exif\x00\x00\x49\x49\x2a\x00\x08\x00\x00\x00\x01\x00\x12\x01\x03\x00\x01\x00\x00\x00\x06\x00\x00\x00\x00\x00\x00\x00' > check_photo_rotated.jpg; tail -c +3 stored.jpg >> check_photo_rotated.jpg`
- `multiline_qr.png` is generated with CoreImage `CIQRCodeGenerator` (`swift -e`) for `0000000000000000000000A5` (brew ImageMagick has no QR coder); `multiline_photo.png` appends the rendered `multiline_receipt.txt` (Menlo 28pt, interline-spacing 12, border 40) and `multiline_qr.png` (`-filter point -resize 280x280 -border 30`) via `magick -background white -gravity center -append`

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
- Formatting a `Decimal` with a precision (`{:.2}`) truncates instead of rounding (`1.016` prints `1.01`): `round_dp` first (`views::money`); summed quantities print through `normalize()` (`1.000 + 1.000` → `2`), unit prices at their stored precision
- A CLI price is never printed without its currency code: pad the amount in its cell first, then append ` {code}` (`17.26 USD`, `1.16 BYN x 1.072      1.24 BYN`). The pending `receipts` list is the known exception, left bare on purpose — its output was frozen when `items` was designed
- Two receipt orders on purpose: `list_pending_receipts` stays `ORDER BY rowid` (the web JSON order and a test pin it), `list_receipts` is `ORDER BY date, rowid` — `analytics_service::journal` groups consecutive equal dates, so a re-sorted `list_receipts` splits a day in two
- Sort by `rowid` (insertion order), never by `id` — UUIDs would randomize it. Dates are ISO TEXT; bind `NaiveDate` directly
- `sqlite::memory:` is private per connection: pools need `max_connections(1)` and no `idle_timeout`/`max_lifetime`; `foreign_keys` is per-connection. Always build pools through `db::connect` — never a one-off PRAGMA
- NBRB has a rate for every calendar date (no walk-back fallback); `Decimal / 0` panics — conversion guards `rate > 0`; a corrupt cached rate refetches and overwrites (`INSERT OR REPLACE`)
- Receipt matching SQL uses `NOT EXISTS (… r.expense_id = expenses.id)`, never `id NOT IN (…)` — NULL pending receipts make `NOT IN` match nothing
- Fiscal id (`find_receipt_uid`): prefers the first `QR <payload>` line whose trimmed payload is 16–40 ASCII alphanumerics (avoiding OCR look-alike misreads on the printed `УИ`), else `УИ: <hex>` (Euroopt) or `УИ <hex>` (Соседи); missing id → BadRequest (can't dedup)
- Receipt date: a date+time pair beats any bare date (promo footers `с dd.mm.yyyy по …` must not hijack it); discount labels `скидка`/`скидка=`/`скидка:` normalize to `-abs`; `ИТОГО К ОПЛАТЕ` is matched case-insensitively (Vision returns mixed case like `иТоГО К ОПЛАТЕ` at some geometries)
- Receipt total (`parse_total`): the amount is the last token of the `ИТОГО К ОПЛАТЕ` line; when the label stands alone (OCR split a two-column row on a tilted photo), the total is the first non-negative amount on the following lines (`total_after_label`) — discounted receipts print `ИТОГО СКИДКА -…` before the payment line. A misread amount on a non-lone label line stays an error, and the items-sum check still rejects a wrong pick
- Price lines & wrapped names: multipliers are Cyrillic `х`/`Х`, Latin `x`/`X`, Соседи `*`, and `×` (U+00D7) — strip via `strip_prefix`, never byte slicing (`&s[1..]` panics on multi-byte chars). A price line may start with an all-digit item code (`parse_coded_price_line`) only when the rest parses as a price line (keeps integer prices like `5 x2 10` codeless). `State::Idle` buffers plain lines since the last boundary (`is_document_line` resets on standalone `док` in any case so `ДОКТОР` stays in names; `is_rule_line` skips lines without any alphanumeric char, such as `-`): coded price lines join all buffered lines with one space, while codeless ones take only the last line (Соседи prints a column header above item 1)
- Card-payment detection (`is_paid_by_card`): case-insensitive `contains("картой")` or a line containing `банккарта` after dropping `' ' | '.' | ',' | ';' | ':' | '-'` (`БАНК.КАРТА`, `БАНК,КАРТА`, etc.) — stays narrow so Euroopt's `Карта "Еплюс"` bonus block on cash receipts stays Cash
- HTML: `looks_like_html` matches a leading `<!doctype`/`<html` or a `<pre` + delimiter byte anywhere — the delimiter rule keeps `<premium` in CSV text out of the HTML branch. Lowercase tags with `to_ascii_lowercase` (byte offsets preserved; Unicode `to_lowercase` can change length); `<` opens a tag only before an ASCII letter/`/`/`!`; the tag-end scan skips `>` inside quoted attributes
- Images must be sniffed before HTML: `looks_like_html` scans the whole payload for `<pre`, which arbitrary image bytes can match
- Vision returns one fragment per column in arbitrary order: the engine sorts by vertical center, joins fragments into a line, then sorts left to right. Boxes come back for the upright image only when the EXIF orientation is passed to `VNImageRequestHandler` — a portrait phone photo is stored sideways
- Vision runs with `usesLanguageCorrection` off (it rewrites product names, codes, УИ) and still confuses look-alike characters in printed `УИ` (`0/O/D`, `1/B`, `8/B`); the engine also runs `VNDetectBarcodesRequest` (`.qr`) in the same handler and prints single-line payloads as `QR <payload>` so deduplication uses the exact QR fiscal id
- `pdftotext`, the OCR engine and argon2 run synchronously in async handlers (accepted tradeoff). Both text extractors go through `run_text_extractor`: broken stdin pipe → BadRequest, missing program → Internal
