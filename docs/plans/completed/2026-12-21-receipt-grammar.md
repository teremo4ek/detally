# Plan: read receipts by a store-neutral grammar

Issue: #56. Branch: `feature/56-receipt-grammar`.

## Context

- Two new real receipt photos failed the local check `live_ocr_real_photos_parse` for different reasons. One is a fiscal receipt whose item lines carry the code, the name, the unit price, the quantity and the line total together; it failed with `no items found in receipt`. The other is a non-fiscal order slip of a cafe; it failed with `receipt has no total`.
- The parser knew one photo layout — wrapped name lines over a coded price line — and several of its rules were narrower than receipts in general:
  - a quantity only with a multiplier (`x`, `х`, `*`, `×`), never with a unit suffix (`1шт`);
  - a decimal point only, although a receipt may print a comma in its totals;
  - one total label, `ИТОГО К ОПЛАТЕ`, although a receipt may print a bare `ИТОГО` or `Итого:`;
  - a date with a four-digit year only, although a receipt may print `16.12.26`, with a label such as `Время:` between the date and the time;
  - the printed `УИ` label in one case, although Vision returns `Уи`.
- Decision: the parser learns the grammar receipts share, not store names. A receipt whose paper carries neither `УИ` nor QR is not imported: it has nothing to deduplicate by. Such a photo is an expected refusal of the local check.

## Changes

- [x] Amounts: `parse_amount` accepts a comma or a point; `parse_quantity` accepts a multiplier prefix or a unit suffix (`1шт`), and `split_price_tail` also takes a multiplier token of its own. A bare number is no quantity, so `code price total` stays out. All three are used by the price line, the discount line, and the total.
- [x] Item lines: `split_price_tail` reads any line that ends with `price [×] quantity total` and returns the text before it; `item_identity` turns that text and the buffered lines into the item's code and name (`INLINE_CODE_MIN_LEN` tells a code from a number that starts a name, such as `400г`); `is_column_header` resets the name buffer on a table header. `parse_coded_price_line` is removed.
- [x] Total: `total_label` recognizes `ИТОГО К ОПЛАТЕ` and a bare `ИТОГО` in any case, never a label followed by `СКИДКА` (a payable line that merely mentions a discount is still a total); the first label line ends the items, and the amount comes from the first `ИТОГО К ОПЛАТЕ` line, else from that first label line.
- [x] Date: `parse_separated_date` reads a four- or a two-digit year; `starts_timestamp` lets one colon-ended label stand between the date and the time; among bare dates a four-digit-year one wins.
- [x] Fiscal id: `printed_fiscal_id` matches the printed `УИ` label in any case.
- [x] `live_ocr_real_photos_parse`: `EXPECTED_REFUSALS` names the photos that must be refused with `no unique id`; a refusal is printed as `refused as expected`, and any other failure reports the recognized lines, numbered.
- [x] Tests on synthetic text only: the inline receipt `INLINE_RECEIPT_TEXT`, the slip `SLIP_RECEIPT_TEXT`, and a unit test for each rule.
- [x] `CLAUDE.md`: the receipt gotchas in the new terms and a `New Receipt Layout` procedure; `README.md`: the receipt paragraph and the test counts.

## Verification

- `cargo test --lib receipt_service`: 80 tests pass (69 before the change); every new test was seen failing, or not compiling, before its rule was written.
- `cargo test ocr -- --ignored`: all eight live OCR checks pass, including the real photos — the new fiscal receipt parses, the non-fiscal slip is `refused as expected`.
- `cargo clippy` and `cargo test`: clean, 264 unit and 62 integration tests.

## Out of scope

- Receipts without `УИ` or QR are not imported (decision of 2026-12-21).
- The OCR engine's tilt handling and row grouping. On a tilted photo the tail of a wrapped name can stand on a line of its own and join the next item's name; the amounts stay correct.
- A total printed above its label on a receipt paid in cash (a `total mismatch` refusal), thousand separators, a unit as a token of its own, item codes with letters, a discount on the whole receipt, and the labels `ВСЕГО` / `К ОПЛАТЕ` without `ИТОГО`: each waits for a sample.
- A tilted photo of a discounted receipt is still refused (plan of 2026-12-16).
