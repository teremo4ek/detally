# CLAUDE.md

Rules for Claude Code. Only what the code and `README.md` don't say. Endpoints, CLI usage, CSV format, receipt matching, and USD conversion are in `README.md`.

# Build & Test

- Build: `cargo build`. Lint: `cargo clippy`. Tests: `cargo test`.
- Narrow a test run: `--lib` for unit tests, `--tests` for integration tests, `--test <file>` for one file, `cargo test <name>` for one test.
- The OCR engine for receipt photos is optional and macOS only: `swiftc -O tools/detally-ocr/main.swift -o tools/detally-ocr/detally-ocr`. Only photo uploads and the `live_ocr_*` tests need it.
- Always run `cargo clippy` and `cargo test` before reporting work as done.

# Workflow

- Start every task with a GitHub issue, in English. Then work on a `feature/<issue#>-<slug>` branch off `main` and open a PR. A docs-only tweak may go straight to `main` when asked.
- Commit messages are in English, imperative mood.
- Plans live in `docs/plans/`, design docs in `docs/superpowers/specs/`. Both are committed.
- A plan is closed when its PR is opened, or when its branch reaches `main` without a PR. Before that, move it to `docs/plans/completed/` and bring its checkboxes up to date: `[x]` for every step done, a short reason on the ones skipped. It stays there for good.

# Code Style

- No comments unless the reason for the code is not obvious.
- No docstrings and no multi-line comment blocks.
- No backwards-compatibility shims and no unused code: delete them. No `_`-prefixed "just in case" variables.
- No `#[allow(dead_code)]` in `src/`. The one exception is shared helpers in `tests/common/mod.rs`.
- Prefer an early return or `?` over nesting.

# Database

- Production holds real user data. Never delete, wipe, or recreate an application database.
- Every schema change is a new numbered file in `migrations/`, safe on a database that already has data. Nothing destructive unless explicitly asked.
- Never edit an existing migration. sqlx checks the checksum of applied migrations, and the app refuses to start when it changed.
- Migrations are built into the binary and run when the server or the CLI starts. Any build pointed at a database migrates it.

# Architecture

- Errors go through `AppError` (`src/common/error.rs`). Add new variants there. Handlers never return raw library errors.
- Registration is CLI-only by design. A test checks that there is no web register endpoint.
- Every import (web upload, URL import, CLI `upload` of a file or of each file in a folder) goes through `expense_service::import_bytes`. It checks the content in a fixed order: PDF, image (JPEG, PNG, HEIC, WebP), HTML, else Monefy CSV. Keep it free of parsing libraries: PDF text comes from `pdftotext`, HTML `<pre>` is read by hand, photo text from the OCR engine. All three receipt kinds end in `receipt_service::import_receipt_text`.
- The OCR engine is `tools/detally-ocr/detally-ocr` (Swift, macOS Vision), run as a separate program. Its path is fixed at build time (`OCR_PROGRAM`). Its interface is neutral, so another OS can drop its own program at the same path. Keep platform-specific code out of Rust.
- Project tooling stays inside the project folder: no system installs, nothing on `PATH`. `pdftotext` is the one old exception, not an example to follow.
- Engine contract: the image comes in on stdin. Text lines go out on stdout, then one `QR <payload>` line per decoded QR code. A failure is a non-zero exit with a message on stderr. The engine must read all of stdin before it writes much: `run_text_extractor` sends the whole input first and reads the output only after that, so an engine that writes earlier can deadlock the upload.
- `helpers::http::fetch_bytes` follows redirects by hand, because the shared HTTP client does not follow them. Every hop must pass the private-address check again.
- `usd_conversion::convert_to_usd` must stay outside transactions. It calls NBRB over HTTP, and a SQLite write transaction held that long blocks other uploads. The web `summary` handler runs it on every request on purpose. CLI `stats` only reads and never converts.
- The web UI is in `static/` and is built into the binary with `include_str!`. A change needs a rebuild, not just a refresh. There is no bundler: `package.json` only has `@playwright/test`.

# Testing

- Unit tests go in `#[cfg(test)] mod tests` in the same file.
- `cargo test` runs offline and needs no OCR engine.
- USD: `import_csv` alone never converts. Tests that check USD amounts seed `nbrb_rates` first: `seed_fixture_rates` or `seed_rate` in `tests/common/mod.rs`, or `usd_conversion::seed_usd_rates` or `seed_usd_rate` inside the crate.
- Photos: tests inject a stub into the private `expense_service::import_bytes_with` instead of running the real engine.
- CLI tests open the temp database with `db::connect`, then start the real binary with `Command::env("DATABASE_URL", …)`. dotenvy never overrides a variable that is already set. A test for a missing `DATABASE_URL` sets it to an empty string: unset, the binary reads `.env`.
- Live tests are `#[ignore]`d:
  - `cargo test --lib nbrb -- --ignored` calls the real NBRB API. Run it when touching NBRB code. A failure there means the API or the network changed, not a regression.
  - `cargo test ocr -- --ignored` runs the real OCR engine (macOS, engine built). Add `--nocapture` to see what was parsed.
- Receipt photos in `tests/fixtures`:
  - `check5`–`check9` are personal receipts. They are gitignored, and their text never goes into a committed file.
  - `check10`–`check18` and `content_*.jpg` are public samples. They are committed.
  - `live_ocr_real_photos_parse` runs on every photo found there. A photo in `EXPECTED_REFUSALS` passes only when it fails with `no unique id`. A photo in `KNOWN_REFUSALS` passes when it fails with any `BadRequest`. Both print `refused as expected`.
- Fixtures that need extra tools: `check.pdf` and `check2.pdf` need `pdftotext`. `check_photo.png`, `check_photo_rotated.jpg`, `multiline_photo.png`, and `blank.png` need the OCR engine.

# New Receipt Layout

`receipt_service::parse_receipt` reads the grammar that receipts share, not store names. So a receipt from an unknown shop with a known layout parses without a change.

When a receipt does not parse:

1. Read the error. It names the failing step: `receipt has no total`, `no items found in receipt`, `cannot parse total '<token>'`, `receipt total mismatch`, or `receipt has no unique id`.
2. Compare the photo with the engine's text: `tools/detally-ocr/detally-ocr < tests/fixtures/check<N>.<ext>`. A test failure shows the recognized lines, numbered.
3. Find out what is wrong:
   - The paper has no `УИ` and no QR code. The receipt is refused on purpose. Add the photo to `EXPECTED_REFUSALS`. Receipts from other countries end here too.
   - OCR noise: a tilted shot splits or glues lines, or reads look-alike characters. Fix it in the parser, with a store-neutral rule. Do not change the engine's row grouping for this unless asked: tilt-aware attempts broke the straight photos.
   - OCR lost a digit or a line, so the items no longer add up to the total. This is not repaired. The total line stays the source of truth, and a guess could import wrong numbers. Add the photo to `KNOWN_REFUSALS` and cover its layout with a clean synthetic test.
   - A new layout: a new way to print an item, a total, a date, or an id. Add a rule, as follows.
4. A rule is store-neutral: it describes what a line looks like, never the shop. Add it only when a sample or the list of mandatory receipt requisites shows it. Check it against every receipt in the parser's tests, then against the real photos: `cargo test ocr -- --ignored`. The items sum decides: a wrong guess must end in an error, never in an import with wrong numbers.
5. Pin the new layout with a synthetic offline test: an invented shop, items, and ids. Never copy lines from a real receipt into a test.

# Receipt Parser

- Fiscal id (`find_receipt_uid`): a decoded QR code wins (`QR <payload>` line). The printed `УИ` is the fallback, because OCR misreads its look-alike characters. No id means a BadRequest: there is nothing to deduplicate by.
- Date: a date followed by a time wins over a bare date. Promo footers carry bare dates.
- Total: the first label line ends the items. The amount is the last amount of the first payable label line (`итого к оплате`, `к оплате`), or of the first label line when none is payable. A lone label takes the first amount on the next lines (`total_after_label`). A misread amount on a label line stays an error and is never taken from another line.
- Discount (`parse_discount_line`): a line that starts with `скидк` and ends with an amount. The sign is ignored. `ИТОГО СКИДКА …` is a summary, not a discount. Discounts after the first total label go to the last item.
- Card payment (`is_paid_by_card`): the card words (`безналичн`, `карт`) are read from the first total label on. Item names contain them too (`Картофель`).
- Multi-byte characters: strip a prefix with `strip_prefix`, never with `&s[1..]`. `х` and `ж` take two bytes, and byte slicing panics on them.
- Images are sniffed before HTML. `looks_like_html` searches the whole payload for `<pre`, and image bytes can match.
- Vision: language correction is off, because it rewrites names, codes, and `УИ`. Pass the EXIF orientation to `VNImageRequestHandler`, or the boxes of a photo stored sideways come back wrong.

# Gotchas

- Monefy CSV has two `currency` headers, which breaks serde. Parse by column index with `.flexible(true)`.
- `Account` is `snake_case` in JSON (`Payment_card`) and has a space in the database (`Payment card`).
- sqlx 0.8 has no `rust_decimal` for SQLite, so amounts are stored as TEXT. Never `SUM(amount)` in SQL: the sum goes through floats. Sum Decimals in Rust (`analytics_service`). `dec!()` needs the `macros` feature.
- `{:.2}` on a `Decimal` cuts off digits instead of rounding. Call `round_dp` first (`views::money`).
- A CLI price always shows its currency code (`17.26 USD`). Pad the cell first, then add the code. The pending `receipts` list is the one exception, left as is on purpose.
- Sort by `rowid`, never by `id`: UUIDs are random. `list_pending_receipts` sorts by `rowid` and `list_receipts` by `date, rowid`. Keep it so: the web JSON order and the `items` journal (`analytics_service::journal`) depend on it.
- `sqlite::memory:` is private to one connection. Such pools need `max_connections(1)` and no `idle_timeout` or `max_lifetime`. Always build pools with `db::connect`, never by hand: `foreign_keys` is set per connection.
- `Decimal / 0` panics, so a rate is used only when it is positive. NBRB has a rate for every date.
- Receipt matching SQL uses `NOT EXISTS`, never `id NOT IN`. `NOT IN` matches nothing while a pending receipt has no expense.
- `pdftotext`, the OCR engine, and argon2 run synchronously in async handlers (accepted). Both text extractors go through `run_text_extractor`: a broken stdin pipe is a BadRequest, a missing program is Internal.

# Debug Mode

- Debug builds only (`src/common/debug_setup.rs`), used by the server and the CLI. Seeds `debug@example.com` / `debug123`, prints a token at startup, and signs tokens with a JWT secret that is public in the source.
- Never point a debug build at a database with real data.
- The server logs errors only. Set `RUST_LOG=info` to see the startup lines and the debug banner. The CLI has no logging.

# CLI Mode

- All session I/O goes through the `LineIo` trait (`src/cli/line_io.rs`): `PlainLineIo` or `EditorLineIo`.
- `upload <folder>` runs one `import_bytes` per file, `.csv` files last, so the receipts are pending before the CSV that matches them. A `BadRequest` is that file's line and the batch goes on. Any other error stops the batch.
- `commands::execute` takes a `progress` callback. A folder upload prints each file's line through it when that file is done, because a photo takes seconds. Only the summary comes back as `Outcome::Output`.
- The editor is used only when both stdin and stdout are TTYs (`should_use_editor`). This keeps scripted runs and tests byte-stable.
- In a TTY, the login and register prompts use an editor without completion or history.
- Ctrl-C and Ctrl-D at a prompt exit cleanly. The one exception is the password prompt in a TTY, where Ctrl-C kills the process.
- Colors (`src/cli/style.rs`) are on only when stdout is a TTY, `NO_COLOR` is unset, and `TERM` is not `dumb`. Tests that depend on colors use `style::lock_style()`.
- The text of an error shown in the CLI comes from `views::error_text`: it drops the `bad request:` prefix of an input error. Use it for a new message, not `e.to_string()`.
