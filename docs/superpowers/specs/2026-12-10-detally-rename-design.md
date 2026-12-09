# Detally rename — design

## Intent

The project was called `rust_ex`, a name that says only "a Rust exercise". It reflects neither what the project does nor why it exists. The project is a tool for controlling personal spending with maximum detail, plus further analysis: Monefy CSV exports provide the transactions, store receipts add line items to matching expenses, and everything is analyzable by category, account, and time, in USD. A possible future direction is tracking the price of the same item from purchase to purchase.

## New name

`detally` — detail + tally, "a detailed tally".

| Surface | Spelling |
| --- | --- |
| Repository, package, binary, User-Agent, CLI prompt | `detally` |
| Web UI title and brand | `Detally` |
| CLI banner | `Detally CLI` |

## Goals

- One name everywhere the project introduces itself: GitHub, package and binary, web UI, CLI, README.
- The README leads with the purpose, not with "practice".

## Non-goals

- The database file and `DATABASE_URL` in the real `.env` — that is data.
- `docs/plans/**` — a record of past work, left as is.
- Module, type, and route names (`expense_service`, `Expense`, `/api/expenses`) — domain vocabulary, not the project name.

## Anti-goal

The name changes and the surroundings break silently: logs disappear (`RUST_LOG` pointing at the old package name), the VS Code launch config stops working, a test fails.

## Constraints

- One word, Latin script, the same for repository, package, and UI.
- No "rust" in the name: the language is an implementation detail.
- The name must leave room to grow: a word about "receipts" or "USD" would age, a word about "detailed record-keeping" will not.

## Approaches

- **A. An existing English word** (`itemized`, `indetail`, `lineitems`). The meaning is read instantly, but the word only mentions money with a tagline, and the words are common.
- **B. A compound word** (`detally`, `itemwise`, `itemtally`, `spendlens`). Short, both halves of the meaning in one word; a second to decode. **Chosen.** Inside it, `detally`: the shortest, sounds like "детали", and does not age with future price analysis.
- **C. A word from the native language or a metaphor** (`podrobno`, `groshy`, `kopeika`). Short and local, but opaque and out of place next to the English UI.

## Decisions made along the way

- The README intro is rewritten purpose-first; the sentence "Built with Rust to practice…" is removed.
- The User-Agent becomes `detally`, the CLI prompt `detally> `, the path placeholder in `.env.sample` `detally.db`.
- The GitHub repository is renamed after the PR is merged, not before.
- `teremo4ek/detally` was free on GitHub at the time of writing. One unrelated repository named `detally` exists elsewhere on GitHub; the web was not checked for products with that name.
