# Plan: accept a receipt total that stands on the line after its label

Issue: #52. Branch: `feature/52-split-receipt-total`.

## Context

- A receipt photo without a discount failed to import with `cannot parse total 'ОПЛАТЕ': Invalid decimal`. The OCR engine returned the totals block with the label and its amount on separate lines:

  ```
  ИТОГО
  <sum>
  ИТОГО К ОПЛАТЕ
  БАНК.КАРТА <total>
  <total>
  ```

- `parse_receipt` took the total from the last token of the `ИТОГО К ОПЛАТЕ` line itself, so a lone label was rejected.
- A discounted receipt carries one more line in that block, so after a lone label the next amount is the negative discount summary:

  ```
  ИТОГО К ОПЛАТЕ
  ИТОГО СКИДКА -<discount>
  БАНК.КАРТА <total>
  ```

- Decision: leave the OCR engine alone and fix this in the parser, covering both layouts, with and without a discount.

## Changes

- [x] `src/common/services/receipt_service.rs`: `parse_receipt` collects the meaningful lines first and iterates them by index; `parse_total` keeps the amount of the label line and, for a lone label only, falls back to `total_after_label`, the first non-negative amount on the following lines. A lone label without an amount keeps the `cannot parse total` error.
- [x] Four unit tests on synthetic text built from `multiline_receipt.txt`: the amount on the next line (both layouts), a mispaired discount amount, a lone label without an amount, and a total that does not match the items.
- [x] `CLAUDE.md` and `README.md` mention the split total; the README test counts are refreshed.

## Verification

- `cargo test --lib receipt_service`: the four new tests pass; three of them failed with the reported error before the fix.
- `cargo test ocr -- --ignored`: all eight live OCR checks pass, including the local real photos.
- `cargo clippy` and `cargo test`: clean, 253 unit and 62 integration tests.

## Out of scope

- Row grouping of the OCR engine on tilted photos. The label and its amount split because the photo is taken at an angle; the same split detaches `Скидка` lines from their amounts, so a tilted photo of a discounted receipt can still fail with `receipt total mismatch`.
