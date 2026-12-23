<p align="center">
  <img src="static/icons/DetallyLogo_white.png" alt="Detally — personal finance, in detail" width="640">
</p>

# Detally

The name blends **detail** and **tally**: a detailed tally of your spending.

Personal spending control with maximum detail. CSV exports from [Monefy](https://www.monefy.com) provide the transactions, store receipts add line items to matching expenses, and everything is analyzed by category, account, and time, with USD conversion built in — through the web UI, the interactive CLI, and JSON endpoints.

## What works where

- **Everyone** — Monefy CSV import in any currency, expenses, and totals in the web UI; analytics by category, account, and timeline in the CLI and the JSON API.
- **Belarus** — BYN expenses get a USD amount at the official NBRB rate; store receipts in BYN are parsed into line items and matched to expenses.
- **Photos** — they need the OCR engine, macOS only for now; the CLI and the API accept them, the web UI does not yet.
- **Receipts without a `УИ` or QR code** — non-fiscal slips, receipts of other countries — are refused.

## Screenshots

The expense list filtered by date, with USD totals:

![Web UI: the expense list filtered by date, with USD totals](docs/screenshots/web-expenses.png)

A transaction with the line items of its receipt:

![Web UI: transaction details with the receipt line items](docs/screenshots/web-receipt-items.png)

## Tech Stack

- **Framework:** axum 0.8
- **Async runtime:** tokio
- **Authentication:** JWT (jsonwebtoken) + Argon2 password hashing
- **CSV parsing:** csv + chrono
- **Money:** rust_decimal — exact decimal amounts, no floating-point drift
- **Validation:** validator
- **Error handling:** thiserror + unified `AppError` with `IntoResponse`
- **Logging:** tracing + tracing-subscriber
- **Configuration:** dotenvy
- **Storage:** SQLite via sqlx 0.8 (runtime queries, embedded migrations)
- **Receipt photos:** an OCR engine in `tools/detally-ocr/` (macOS Vision, Swift) run as an external process behind a neutral contract — no Rust dependency

## Endpoints

### Public

| Method | Path                 | Description             |
| ------ | -------------------- | ----------------------- |
| `GET`  | `/health`            | Health check            |
| `POST` | `/api/auth/login`    | Login and get JWT token |

There is no registration endpoint: accounts are created in the CLI (see [CLI Mode](#cli-mode)).

### Protected (require `Authorization: Bearer <token>`)

| Method   | Path                         | Description                                                 |
| -------- | ---------------------------- | ----------------------------------------------------------- |
| `POST`   | `/api/expenses/upload`       | Upload a Monefy CSV file or a receipt (PDF, HTML, or photo) |
| `POST`   | `/api/receipts/url`          | Import a receipt (PDF, HTML, or photo) from a URL           |
| `GET`    | `/api/expenses`              | List expenses with filters and pagination                   |
| `PUT`    | `/api/expenses/{id}`         | Edit an expense                                             |
| `DELETE` | `/api/expenses/{id}`         | Delete an expense                                           |
| `GET`    | `/api/expenses/{id}/receipt` | Receipt line items attached to an expense                   |
| `GET`    | `/api/receipts/pending`      | Receipts stored but not yet matched to an expense           |

### Analytics (require `Authorization: Bearer <token>`)

| Method | Path                         | Description                                |
| ------ | ---------------------------- | ------------------------------------------ |
| `GET`  | `/api/analytics/summary`     | Total income, expenses, and net            |
| `GET`  | `/api/analytics/by-category` | Breakdown by expense category              |
| `GET`  | `/api/analytics/by-account`  | Breakdown by account (Cash / Payment card) |
| `GET`  | `/api/analytics/timeline`    | Daily, weekly, monthly, or yearly timeline |

Query parameters for analytics: `from`, `to` (dates in `YYYY-MM-DD` format), `description` (case-insensitive substring search), `group_by` (timeline only: `day`, `week`, `month`, or `year`; defaults to `day`, unknown values return 400).

`summary` totals are in USD and skip expenses that have no USD amount yet; `by-category`, `by-account`, and `timeline` use the expenses' original currency.

Query parameters for expenses list: `from`, `to` (dates in `YYYY-MM-DD` format), `category`, `account` (exact match: `Cash` or `Payment card`), `description` (case-insensitive substring search), `page` (default 1), `per_page` (default 50, max 100).

## Money in JSON

Amounts are stored and aggregated with `rust_decimal` (exact decimal arithmetic). All amounts are positive; the `kind` field (`expense` or `income`) tells the direction. Money fields in JSON responses are strings, preserving exactness:

```json
{
  "total_income": "280.90",
  "total_expense": "199.47",
  "net": "81.43"
}
```

This is the `GET /api/analytics/summary` response; its totals are in USD (see [USD Conversion](#usd-conversion)).

## Quick Start

```sh
# Configure environment (set DATABASE_URL to a path outside the repo)
cp .env.sample .env

# Build and run the web server
cargo run

# Run the interactive CLI (no server required)
cargo run -- cli

# Run tests
cargo test

# Lint
cargo clippy
```

The web UI is served at `http://localhost:3000` (`PORT` in `.env`). Accounts are registered in the CLI (`cargo run -- cli`, pick `Register`); the web UI only signs in existing users. In the browser you can upload a CSV or a receipt (file or URL), filter by date, search descriptions, and open a transaction to see its receipt items, edit it, or delete it.

## CSV Format

The API accepts CSV files in the Monefy export format:

```csv
date,account,category,amount,currency,converted amount,currency,description
4/22/2026,Cash,Food,-17.26,BYN,-17.26,BYN,Groceries
4/22/2026,Cash,Deposits,100,BYN,100,BYN,
```

- Date format: `M/D/YYYY`
- Negative `amount` = expense, positive = income (import normalizes rows to a positive `amount` plus a `kind` of `expense` or `income`)
- Categories: any non-empty category from the export is accepted (Monefy defaults and custom ones, e.g. "Eating out")
- Supported accounts: Cash, Payment card
- Rows already stored (same date, account, category, amount, kind, and currency) are skipped and counted in `duplicates`, so the same export can be uploaded again safely

CSV upload response (`201 Created`):

```json
{
  "imported": 12,
  "duplicates": 0,
  "receipts_attached": 1,
  "converted": 12,
  "skipped": 0
}
```

`receipts_attached` is the number of pending receipts matched by this import (see [Receipts](#receipts)); `converted` and `skipped` come from the [USD Conversion](#usd-conversion) step.

## Receipts

`upload` also accepts store receipts (Euroopt PDF, Соседи HTML, and photos of fiscal receipts) as PDF files, HTML pages, or photos, sent as a file or fetched from a URL (`POST /api/receipts/url`, CLI `upload <url>` — `http`/`https` only, 2 MiB max, private-network addresses rejected). PDFs need a text layer (no OCR) and `pdftotext` from poppler on `PATH`.

Photos (JPEG, PNG, HEIC, WebP) are read by an OCR engine that lives in the project folder: nothing is installed system-wide and nothing is looked up on `PATH`. Build it once on macOS (needs Xcode or its command line tools):

```sh
swiftc -O tools/detally-ocr/main.swift -o tools/detally-ocr/detally-ocr
```

The engine has a neutral contract, so another OS can drop in its own executable at the same path without a change to the import pipeline: the image bytes go in on stdin, recognized text lines come out on stdout followed by one `QR <payload>` line per decoded QR code, and a failure is a non-zero exit with a message on stderr. The engine has to read stdin to the end before it writes more than a pipe buffer to stdout or stderr, because the caller sends the whole image first and reads the two pipes only afterwards. A photo then goes through the same parser, matching, and pending logic as a PDF or HTML receipt. Receipts are read by the grammar they share rather than per store, so Euroopt PDF, Соседи HTML and photos of other fiscal receipts go through the same rules. An item is any line that ends with a unit price, a quantity, and a line total — price and quantity in either order — or with a quantity and a line total when the price is not printed; the item's code and name are whatever precedes them — on the same line, on the lines above, or both when a long name wraps. Amounts take a dot or a comma and may carry a leading `=` or a trailing currency code, a quantity is a number with a multiplier (`x`, `х`, `*`, `×`) or a unit (`1шт`), and the total is the last amount of the `ИТОГО К ОПЛАТЕ`, `ИТОГО` or `К ОПЛАТЕ` line, which may also stand on the line after its label. The items sum is cross-checked against the total, so a misread receipt is rejected instead of imported with wrong numbers. When a photo's QR code decodes to a fiscal id, the parser uses it instead of the printed `УИ` so OCR look-alike misreads do not break deduplication. A receipt whose paper carries neither a `УИ` nor a QR code — a non-fiscal slip, such as a cafe's order slip — is refused, because there is nothing to deduplicate it by; a receipt of another country is refused for the same reason. Without the built engine, uploading a photo fails with an error that names the path to build. Photos are a CLI feature for now: the CLI reads a photo straight from disk, while the web endpoint keeps the default 2 MB request limit and the web UI has no photo handling yet.

Receipts **never create or modify transactions** — the CSV stays the single source of truth for balances and analytics. A receipt _enriches_ an existing expense:

1. The parser extracts the date, total, account (card vs cash), the unique fiscal id (from the receipt's QR code when decoded, otherwise the printed `УИ`), and every line item (code, name, unit price, quantity, discount, line total); the items sum is cross-checked against the receipt total.
2. The receipt is matched against the user's expenses by date (`kind = expense`, currency `BYN`, no receipt attached yet): an exact `amount == total` match wins (first in insertion order), otherwise the closest free expense within 1 BYN attaches (minimal delta, earliest on ties).
3. On a match, the receipt is linked to that expense together with its line items (`GET /api/expenses/{id}/receipt` returns them).
4. No match → the receipt is stored as **pending** with a clear warning (`GET /api/receipts/pending`, CLI `receipts`); every later CSV import retries matching and reports `receipts_attached` (exact matches for all pending receipts are tried before any tolerance match).
5. Re-uploading a receipt with the same `УИ` is reported as a duplicate; if the stored copy is still pending, the re-upload retries matching it against a free expense.
6. Deleting an expense reverts its receipt to pending (`ON DELETE SET NULL`), so it re-attaches when the CSV row reappears.

Receipt upload response (`201 Created`):

```json
{
  "status": "attached",
  "date": "2026-11-02",
  "total": "11.51",
  "currency": "BYN",
  "item_count": 4,
  "expense_id": "0b0e8b4e-…",
  "converted": 0,
  "skipped": 0
}
```

`status` is `attached`, `pending`, or `duplicate`.

## USD Conversion

Every expense carries a USD amount in `amount_usd`, filled in on every upload, edit, and `summary` request:

- USD expenses copy `amount` into `amount_usd`.
- BYN expenses are converted with the official [NBRB](https://www.nbrb.by/apihelp/exrates) rate for the expense date (rates are cached in the database).
- Expenses in other currencies keep `amount_usd` empty.
- Conversion is best-effort: when the NBRB rate can't be fetched, a BYN expense stays unconverted — counted in `skipped` — and is retried on the next upload.

Analytics `summary` and CLI `stats` (USD by default) leave unconverted expenses out of their sums.

## Example Usage

```bash
# Register (CLI only): `cargo run -- cli` and pick "Register"
# Login
curl -X POST http://localhost:3000/api/auth/login \
  -H "Content-Type: application/json" \
  -d '{"email": "user@example.com", "password": "password123"}'

# Upload CSV
curl -X POST http://localhost:3000/api/expenses/upload \
  -H "Authorization: Bearer <token>" \
  -F "file=@monefy.csv"

# Upload a receipt (PDF or HTML) — same endpoint
curl -X POST http://localhost:3000/api/expenses/upload \
  -H "Authorization: Bearer <token>" \
  -F "file=@receipt.pdf"

# Upload a receipt photo — same endpoint
curl -X POST http://localhost:3000/api/expenses/upload \
  -H "Authorization: Bearer <token>" \
  -F "file=@receipt.jpg"

# Import a receipt from a URL
curl -X POST http://localhost:3000/api/receipts/url \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{"url": "<url>"}'

# List expenses, search by description
curl "http://localhost:3000/api/expenses?description=groceries" \
  -H "Authorization: Bearer <token>"

# Edit an expense
curl -X PUT http://localhost:3000/api/expenses/<id> \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{"date": "2026-04-22", "account": "cash", "category": "Food", "amount": "17.26", "kind": "expense", "currency": "BYN", "description": "Groceries"}'

# Get summary
curl http://localhost:3000/api/analytics/summary \
  -H "Authorization: Bearer <token>"

# Get breakdown by category
curl http://localhost:3000/api/analytics/by-category?from=2026-04-01&to=2026-04-30 \
  -H "Authorization: Bearer <token>"

# Get daily timeline
curl http://localhost:3000/api/analytics/timeline?group_by=day \
  -H "Authorization: Bearer <token>"
```

## CLI Mode

An interactive console session with the same data pipeline, no web server required:

```sh
cargo run -- cli
```

On start, pick `Login` or `Register` — registration is CLI-only.

| Command                                | Description                                                               |
| -------------------------------------- | ------------------------------------------------------------------------- |
| `upload <path\|url>`                    | Import a Monefy CSV or a receipt (PDF or HTML file, photo, or URL)        |
| `stats`                                | Overview: summary + category breakdown                                    |
| `stats summary / category / account`   | Single view                                                               |
| `stats timeline [day\|week\|month\|year]` | Spending over time (defaults to month)                                    |
| `native`                               | Stats modifier: original-currency sums; mixed currencies fall back to USD |
| `items`                                | Receipt items by day and receipt (BYN)                                    |
| `items top [N]`                        | Top products by amount spent (default 10)                                 |
| `items find <text>`                    | Receipt lines whose name contains the text; the text is the rest of the line |
| `receipts`                             | Show pending receipts (waiting for a matching CSV import)                 |
| `unconverted`                          | Show expenses still missing a USD amount                                  |
| `day\|week\|month\|year [last]`        | Optional period for `stats` and `items` instead of dates: current or previous day, week (Mon–Sun), month or year |
| `from <date>` / `to <date>`            | Optional date filters for `stats` and `items` (YYYY-MM-DD)                |
| `help` / `exit` / `quit`               | Usage / quit                                                              |

Data persists in the SQLite database across runs: the CLI loads `.env` and requires `DATABASE_URL` exactly like the server; no HTTP listener is started.

Stats amounts are in USD by default; expenses still missing a USD amount are left out of the sums and counted in a caption.

`items` amounts are always in BYN. Both attached and pending receipts (not yet matched to a CSV row) are listed; pending ones are marked `pending`. A period or a single `YYYY-MM-DD` date cannot be combined with `from`/`to`, and `find` takes the rest of the line:

```text
items                                   every receipt item, grouped by day and receipt
items week / items last month           the same for a period
items top 5 find молоко                 ranking of the products whose name contains the text
items from 2026-12-01 to 2026-12-31     the same for an explicit date range
```

The same data as in the screenshots, through the CLI:

```text
detally> items
Receipts for all dates

2026-11-02  1 receipt  11.51 BYN
     11.51 BYN  Payment card  Euroopt  Food
        1.16 BYN x 1.072      1.24 BYN  Яблоко РБ 1кг
        2.99 BYN x 1          2.99 BYN  Риет-салат "САМОЕ ВРЕМЯ"(ветч/сыр)140г
        3.99 BYN x 1          3.99 BYN  Хлопья "ГЕРКУЛЕС"(овс.,монастыр.) 500г
        3.29 BYN x 1          3.29 BYN  Мак.изд. "BONERO" (спагетти) 400г

1 receipt, 4 items, 11.51 BYN

detally> stats
(1 expense excluded, no USD amount)

Total income        281.06 USD
Total expense       203.66 USD
Net                  77.40 USD

Category                  Amount    Share
Food                  117.73 USD   57.81%
Gifts                  27.67 USD   13.59%
Communications         11.57 USD    5.68%
Entertainment          11.25 USD    5.52%
Toiletry                9.72 USD    4.77%
House                   9.32 USD    4.58%
Eating out              9.10 USD    4.47%
Transport               3.74 USD    1.84%
Bills                   3.56 USD    1.75%
```

## Project Structure

```
src/
├── lib.rs                  # library root (used by integration tests)
├── main.rs                 # dispatch: no args → server, "cli" → console mode
├── common/                 # shared between web and CLI
│   ├── config.rs           # environment configuration
│   ├── db.rs               # SQLite pool + migrations
│   ├── debug_setup.rs      # debug-only user seeding and token banner
│   ├── error.rs            # unified error type
│   ├── state.rs            # shared application state
│   ├── models/             # User, Expense, Receipt, DTOs
│   ├── services/           # auth, CSV import, receipts, analytics, USD conversion
│   └── helpers/            # NBRB exchange rates, URL fetching
├── web/
│   ├── routes.rs           # route definitions
│   ├── handlers/           # auth, expenses, receipts, analytics
│   └── middleware/auth.rs  # JWT extractor
└── cli/
    ├── session.rs          # interactive loop (login/register menu, commands)
    ├── commands.rs         # command parsing and execution
    ├── line_io.rs          # LineIo trait: plain stdio or a rustyline editor
    ├── style.rs            # terminal colors
    └── views.rs            # text table rendering

static/
├── index.html              # web UI, embedded into the binary
├── app.js
├── style.css
└── icons/                  # logos (DetallyLogo.png, DetallyLogo_white.png) and the social preview (DetallyLogo_social.png)

migrations/
└── 0001_init.sql           # schema

tests/
├── common/mod.rs               # test helpers
├── auth_tests.rs               # authentication tests
├── expenses_tests.rs           # expenses + receipt upload tests
├── analytics_tests.rs          # analytics tests
├── cli_tests.rs                # CLI integration tests (spawn the binary)
├── fixtures/monefy.csv         # sample CSV for tests
├── fixtures/receipt_match.csv  # one-row CSV matching check.pdf by date + total
├── fixtures/check.pdf          # Euroopt receipt for tests
├── fixtures/check2.pdf         # Euroopt receipt with per-item discounts
├── fixtures/check3.html        # Соседи receipt for tests
├── fixtures/check4.html        # Соседи receipt with a discount line
├── fixtures/check_photo.png    # check.pdf text rendered as an image, for the OCR tests
├── fixtures/check_photo_rotated.jpg  # the same image stored sideways, EXIF orientation 6
├── fixtures/multiline_receipt.txt    # synthetic wrapped-name / coded-price receipt text
├── fixtures/multiline_qr.png         # QR code for the synthetic receipt's fiscal id
├── fixtures/multiline_photo.png      # multiline_receipt.txt rendered with its QR code
└── fixtures/check10–check18, content_*.jpg  # public sample receipt photos (open sources) for the live OCR check

docs/
└── screenshots/            # web UI screenshots used in this README

tools/
└── detally-ocr/main.swift      # OCR engine for receipt photos (macOS Vision)
```

## Testing

- **285 unit tests** — CSV and receipt parsing, receipt matching, analytics calculations, JWT generation/validation, password hashing, NBRB rate parsing, receipt photo sniffing and routing, CLI commands/session. Nine more are live checks kept behind `#[ignore]` (see below)
- **62 integration tests** — 40 web flows via `tower::ServiceExt::oneshot`, 22 CLI flows by spawning the real binary (including data persistence across runs). Two more live OCR flows are kept behind `#[ignore]`

```sh
cargo test                              # run all tests (offline, no OCR engine needed)
cargo test --lib nbrb -- --ignored      # live NBRB API check (needs network)
cargo test ocr -- --ignored             # live OCR check (needs the built engine, macOS)
cargo test ocr -- --ignored --nocapture # include printed summary for local real photos
cargo test -- --test-threads=1          # sequential (useful for shared state)
```

## Key Patterns

- **Custom extractor** — `AuthUser` implements `FromRequestParts<AppState>` to extract user from JWT
- **Unified error handling** — `AppError` enum with `impl IntoResponse` for consistent JSON error responses
- **Connection pool** — `sqlx::SqlitePool` in `AppState`; concurrent SQLite writers serialized by the pool and busy timeout
- **Separation of concerns** — handlers (HTTP layer), services (business logic), models (data types)
- **Exact money** — `rust_decimal::Decimal` end-to-end, serialized as JSON strings

## License

Released under the [MIT License](LICENSE).
