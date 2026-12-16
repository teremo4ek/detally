# Plan: print the currency after every price in the CLI item reports

Issue: #54. Branch: `feature/54-item-price-currency`.

## Context

- `stats` prints every amount with its currency code (`17.26 USD`), but the item reports (`items`, `items top`, `items find`) print an item's prices as bare numbers. Only the day header, the receipt line and the footer totals carry `BYN`:

  ```
  2026-12-14  2 receipts  5.62 BYN
        4.23 BYN  Payment card  Euroopt  Food
      1.16 x 1.072      1.24  Яблоко РБ 1кг
  ```

- Decision: the code goes after every price in place, the same cell as in `stats` — the amount stays right-aligned in its cell, then a space and the code. Cell widths do not change, so number precision stays as it is: unit prices at their stored precision, sums through `views::money`.

  ```
  2026-12-14  2 receipts  5.62 BYN
        4.23 BYN  Payment card  Euroopt  Food
      1.16 BYN x 1.072      1.24 BYN  Яблоко РБ 1кг
  ```

- Rejected: the code in the column header only, because `stats` puts it in every cell; a helper shared with the stats views, because stats take the code from the caller while receipts use `receipt_service::CURRENCY` and the output would not change.

## Changes

- [x] `src/cli/views.rs`: `render_item_journal`, `render_found_items` and `render_top_products` append ` {CURRENCY}` to every price placeholder. The ranking header gains ` BYN` after `Amount`, so `Share` and `Product` stay over their cells. Six hard-coded `BYN` literals in the day header and the footers read `CURRENCY` instead; their output does not change.
- [x] The unit tests in `src/cli/views.rs` and `src/cli/commands.rs` and the CLI integration tests in `tests/cli_tests.rs` expect the new lines. They were updated first and failed on the bare prices.
- [x] `CLAUDE.md` records the rule that a CLI price is never printed without its currency code, with the pending `receipts` list as the known exception; the output samples in `docs/superpowers/specs/2026-12-14-cli-items-stats-design.md` are refreshed.

## Verification

- `cargo test --lib views` (25 passed) and `cargo test --test cli_tests items` (4 passed): the exact lines from the samples above.
- `cargo clippy` and `cargo test`: clean, 253 unit and 62 integration tests, offline.
- `cargo run -- cli` against a throwaway database: `items`, `items top 3` and `items find МОЛОКО` print the code after every price.
- A fresh-context review of the branch found the `CLAUDE.md` rule stated too broadly; a follow-up commit scopes it to prices.

## Out of scope

- The `receipts` list prints receipt totals without a code; the #50 design left that output unchanged.
- The receipt table of the web UI (`static/app.js`) prints bare prices as well.
