<p align="center">
  <img src="static/icons/DetallyLogo_white.png" alt="Detally — personal finance, in detail" width="640">
</p>

# Detally

The name blends **detail** and **tally**: a detailed tally of your spending.

Personal spending control with maximum detail. CSV exports from [Monefy](https://www.monefy.com) provide the transactions, and store receipts add line items to matching expenses. Everything is analyzed by category, account, and time, with USD conversion built in. Use it through the web UI, the interactive CLI, or the JSON API.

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

- **Web server:** axum 0.8 with tokio
- **Storage:** SQLite via sqlx 0.8
- **Money:** rust_decimal, so amounts stay exact
- **Sign-in:** JWT with Argon2 password hashing
- **Receipt photos:** an OCR engine in `tools/detally-ocr/` (Swift, macOS Vision), run as a separate program

## Endpoints

### Public

| Method | Path              | Description             |
| ------ | ----------------- | ----------------------- |
| `GET`  | `/health`         | Health check            |
| `POST` | `/api/auth/login` | Login and get JWT token |

There is no registration endpoint: accounts are created in the CLI (see [CLI Mode](#cli-mode)).

### Protected

All of these need `Authorization: Bearer <token>`.

| Method   | Path                         | Description                                                 |
| -------- | ---------------------------- | ----------------------------------------------------------- |
| `POST`   | `/api/expenses/upload`       | Upload a Monefy CSV file or a receipt (PDF, HTML, or photo) |
| `POST`   | `/api/receipts/url`          | Import a receipt (PDF, HTML, or photo) from a URL           |
| `GET`    | `/api/expenses`              | List expenses with filters and pagination                   |
| `PUT`    | `/api/expenses/{id}`         | Edit an expense                                             |
| `DELETE` | `/api/expenses/{id}`         | Delete an expense                                           |
| `GET`    | `/api/expenses/{id}/receipt` | Receipt line items attached to an expense                   |
| `GET`    | `/api/receipts/pending`      | Receipts stored but not yet matched to an expense           |
| `GET`    | `/api/analytics/summary`     | Total income, expenses, and net                             |
| `GET`    | `/api/analytics/by-category` | Breakdown by expense category                               |
| `GET`    | `/api/analytics/by-account`  | Breakdown by account (Cash / Payment card)                  |
| `GET`    | `/api/analytics/timeline`    | Daily, weekly, monthly, or yearly timeline                  |

Query parameters:

- `from`, `to` — dates in `YYYY-MM-DD`
- `description` — case-insensitive search (expenses list and analytics)
- `category`, `account` — expenses list only; `account` is `Cash` or `Payment card`
- `page`, `per_page` — expenses list only; the defaults are 1 and 50, `per_page` is 100 at most
- `group_by` — timeline only: `day` (default), `week`, `month`, or `year`; an unknown value returns 400

`summary` totals are in USD and skip expenses that have no USD amount yet. The other analytics endpoints use the expenses' original currency.

Money fields in JSON responses are strings, so amounts stay exact (`"199.47"`). All amounts are positive; the `kind` field (`expense` or `income`) shows the direction.

## Quick Start

```sh
# Set up the environment: copy the sample and point DATABASE_URL to a path outside the repo
cp .env.sample .env

# Build and run the web server
cargo run

# Run the interactive CLI (no server needed)
cargo run -- cli

# Run tests
cargo test

# Lint
cargo clippy
```

The web UI is at `http://localhost:3000` (`PORT` in `.env`). Register an account in the CLI (`cargo run -- cli`, pick `Register`); the web UI only signs in existing users. In the browser you can upload a CSV or a receipt (file or URL), filter by date, search descriptions, and open a transaction to see its receipt items, edit it, or delete it.

## CSV Format

The API accepts CSV files in the Monefy export format:

```csv
date,account,category,amount,currency,converted amount,currency,description
4/22/2026,Cash,Food,-17.26,BYN,-17.26,BYN,Groceries
4/22/2026,Cash,Deposits,100,BYN,100,BYN,
```

- Dates are in `M/D/YYYY` format.
- A negative `amount` is an expense, a positive one is income.
- Any non-empty category is accepted, including custom ones.
- Accounts: `Cash` and `Payment card`.
- A row that is already stored is skipped and counted in `duplicates`, so the same file can be uploaded again safely. A row counts as stored when its date, account, category, amount, kind, and currency all match.

The response counts `imported` and `duplicates`. It also has `receipts_attached`, `converted`, and `skipped` (see [Receipts](#receipts) and [USD Conversion](#usd-conversion)).

## Receipts

`upload` also accepts store receipts as PDF, HTML, or photos (JPEG, PNG, HEIC, WebP), as a file or from a URL (`POST /api/receipts/url`, CLI `upload <url>`). A URL must use `http` or `https`. The content is 2 MiB at most, and private-network addresses are rejected.

PDFs need a text layer and `pdftotext` from poppler on `PATH`.

Photos are read by an OCR engine that lives in the project folder, so nothing is installed system-wide. Build it once on macOS (needs Xcode or its command line tools):

```sh
swiftc -O tools/detally-ocr/main.swift -o tools/detally-ocr/detally-ocr
```

Receipts **never create or modify transactions**. The CSV stays the single source of truth for balances and analytics. A receipt only adds line items to an existing expense:

1. The parser reads the date, total, payment type (card or cash), fiscal id (from the QR code, or the printed `УИ`), and every line item. The items must add up to the total, or the receipt is rejected.
2. The receipt is matched to an expense of the same day, in BYN, that has no receipt yet. An exact amount match wins. Otherwise the closest expense within 1 BYN is used.
3. With a match, the line items are linked to that expense (`GET /api/expenses/{id}/receipt`). Without one, the receipt is stored as **pending** (`GET /api/receipts/pending`, CLI `receipts`), and every later CSV import tries to match it again.
4. The same receipt uploaded again is a **duplicate**. When an expense is deleted, its receipt goes back to pending.

The response `status` is `attached`, `pending`, or `duplicate`.

## USD Conversion

Every expense has a USD amount in `amount_usd`. It is filled in on every upload, edit, and `summary` request:

- USD expenses: `amount_usd` is a copy of `amount`.
- BYN expenses: converted at the official [NBRB](https://www.nbrb.by/apihelp/exrates) rate for the expense date. Rates are cached in the database.
- Other currencies: `amount_usd` stays empty.

When the NBRB rate can't be fetched, the expense is counted in `skipped` and tried again on the next upload. Analytics `summary` and CLI `stats` (USD by default) leave expenses without a USD amount out of their sums.

## Example Usage

```bash
# Login
curl -X POST http://localhost:3000/api/auth/login \
  -H "Content-Type: application/json" \
  -d '{"email": "user@example.com", "password": "password123"}'

# Upload a Monefy CSV, a receipt PDF or HTML page, or a receipt photo: same endpoint
curl -X POST http://localhost:3000/api/expenses/upload \
  -H "Authorization: Bearer <token>" \
  -F "file=@monefy.csv"

# Get the summary
curl http://localhost:3000/api/analytics/summary \
  -H "Authorization: Bearer <token>"
```

## CLI Mode

An interactive console session with the same data, no web server needed:

```sh
cargo run -- cli
```

On start, pick `Login` or `Register`. Registration is CLI-only.

| Command                                    | Description                                                                                              |
| ------------------------------------------ | -------------------------------------------------------------------------------------------------------- |
| `upload <path\|url\|folder>`               | Import a Monefy CSV or a receipt (PDF or HTML file, photo, or URL), or every file in a folder            |
| `stats`                                    | Overview: summary and category breakdown                                                                 |
| `stats summary / category / account`       | One of these views                                                                                       |
| `stats timeline [day\|week\|month\|year]`  | Spending over time (default: month)                                                                      |
| `native`                                   | Modifier for `stats`: sums in the original currency; mixed currencies fall back to USD                   |
| `items`                                    | Receipt items by day and receipt (BYN)                                                                   |
| `items top [N]`                            | Top products by amount spent (default 10)                                                                |
| `items find <text>`                        | Receipt lines whose name contains the text                                                               |
| `receipts`                                 | Pending receipts, waiting for a matching CSV import                                                      |
| `unconverted`                              | Expenses still missing a USD amount                                                                      |
| `day\|week\|month\|year [last]`            | Period for `stats` and `items` instead of dates: the current or the previous day, week (Mon–Sun), month, or year |
| `from <date>` / `to <date>`                | Date filters for `stats` and `items` (`YYYY-MM-DD`)                                                      |
| `help` / `exit` / `quit`                   | Show usage, quit                                                                                         |

The CLI uses the same `.env` and `DATABASE_URL` as the server. The data stays in the SQLite database between runs, and no web server is started.

`upload` also takes a folder. Every file directly in it is imported, one line per file; subfolders are skipped. A file that cannot be imported is listed with its reason and the rest go on; a missing tool or a database error stops the batch. The files go by name, `.csv` last, so the receipts are imported before the CSV that matches them. `~` works in a path. A file is 64 MiB at most, alone or in a folder.

```text
detally> upload ~/receipts
Importing 5 files from ~/receipts (2 subfolders skipped)
check.pdf                 receipt 2026-11-02, 11.51 BYN, 4 items, pending
check3.html               receipt 2026-09-15, 13.76 BYN, 6 items, pending
check_photo.png           receipt already uploaded: 2026-11-02, 11.51 BYN (still pending)
notes.txt                 not imported: expected at least 8 columns, got 1
monefy.csv                41 expenses imported

5 files: 2 receipts imported, 41 expenses imported, 1 duplicate, 1 file not imported
Converted 40 expenses to USD
```

`stats` shows USD by default and leaves out expenses that have no USD amount yet; a caption says how many. `items` is always in BYN. It lists attached and pending receipts, and pending ones are marked `pending`. A period or a single date cannot be combined with `from`/`to`:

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
Expenses for all dates
(1 expense excluded, no USD amount)

Total income        281.06 USD
Total expense       203.66 USD
Net                  77.40 USD

Category                  Amount    Share
Food                  117.73 USD   57.81%  ████████████
Gifts                  27.67 USD   13.59%  ███
Communications         11.57 USD    5.68%  █
Entertainment          11.25 USD    5.52%  █
Toiletry                9.72 USD    4.77%  █
House                   9.32 USD    4.58%  █
Eating out              9.10 USD    4.47%  █
Transport               3.74 USD    1.84%  █
Bills                   3.56 USD    1.75%  █
```

## Project Structure

```
src/
├── main.rs           # entry point: starts the server, or the CLI with the `cli` argument
├── common/           # shared by the server and the CLI: config, database, models, services
├── web/              # routes, handlers, and the auth middleware
└── cli/              # the interactive session: commands, line editor, colors, views

static/               # web UI (HTML, JS, CSS), built into the binary
migrations/           # SQLite schema migrations
tests/                # integration tests and fixtures
tools/detally-ocr/    # OCR engine for receipt photos (Swift, macOS Vision)
docs/                 # plans and screenshots
```

## Testing

Tests run offline and need no OCR engine. The CLI tests start the real program.

```sh
cargo test                          # all tests
cargo test --lib nbrb -- --ignored  # live NBRB API check (needs network)
cargo test ocr -- --ignored         # live OCR check (needs the built engine, macOS)
```

## License

Released under the [MIT License](LICENSE).
