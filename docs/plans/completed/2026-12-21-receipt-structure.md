# Plan: parse unfamiliar receipts by the rules real samples show

Issue: #58. Branch: `feature/58-receipt-structure`.

## Context

- `parse_receipt` in `src/common/services/receipt_service.rs` reads receipts of stores it has never seen when they follow the shared structure of a Belarusian payment document. This is the second pass, after #56 and PR #57.
- Thirteen public sample images were added to `tests/fixtures`: `check10`–`check18` and `content_*.jpg`. They come from open sources and belong in the repository (step 2); the personal photos `check5`–`check9` stay gitignored.
- The live check `cargo test --lib live_ocr_real_photos_parse -- --ignored` is red on nine of the new samples. The personal photos pass.
- Every sample was read against the engine's output. Seven rules come out of the samples, four out of the list of mandatory requisites, and five rules of the first draft are dropped: no sample shows them.

## Decisions

1. A rule exists only where a sample or the list of mandatory requisites shows it, and it is stated by what a line looks like, never by store.
2. Existing tests stay as they are. Every rule gets a new synthetic test with an invented shop and invented values, and the live check learns the samples that must stay refusals.
3. The payable total line stays authoritative. A misread total is an error and is never replaced from another line: two tests pin it (`test_parse_receipt_total_mismatch_is_error`, `test_parse_receipt_split_total_mismatch_is_error`). A photo on which OCR lost a digit of the total is refused; a clean synthetic test pins its layout.
4. Receipts of another country are not imported. They carry no `УИ` and their QR code is not an id, so the existing check refuses them. Importing another currency is a separate task.
5. The items sum stays the arbiter: a wrong guess must end in an error, never in an import with wrong numbers.

## Samples

| Sample | What the paper shows | Today | After the work |
|---|---|---|---|
| `check10.png` | a tax authority's sample: `=price *quantity =total` on a row of its own | `no items` | imports, 3 items |
| `check16.jpeg` | `price x quantity total BYN`, the label `К оплате:` | `no total` | imports, 1 item |
| `check12.jpg` | price, multiplier and quantity glued, paid cashless | `no items` | imports, 2 items |
| `check15.jpg` | OCR spoiled the total label | `no total` | refused |
| `check11.jpg` | 2018: an item without a name and without a total | `no total` | refused |
| `check13.jpg` | 2017: the first item's price row is lost to OCR, no `УИ`, no QR | `cannot parse total` | refused |
| `check14.jpeg` | 2016: no `УИ`, no QR, total not read | `cannot parse total` | refused |
| `check17.jpg`, `check18.png` | receipts of another country, in rubles | `no total`, `cannot parse total` | refused |
| `content_santa.jpg` | the quantity comes first | not in the check | refused: a digit of the total is lost; the layout is pinned by a synthetic test |
| `content_grin.jpg`, `content_almi.jpg` | code, quantity and line total, no unit price | not in the check | refused: the payable amount is not read; the layout is pinned by a synthetic test |
| `content_feroniya.jpg` | the price row stands alone, without a code | not in the check | refused: a digit is lost in all three totals |

## Rules out of the samples

All of them change the parsing code of `src/common/services/receipt_service.rs`.

1. **`=` before an amount.** `parse_amount` drops one leading `=`, which covers items, totals and discounts at once.
2. **A currency code after an amount.** On an item line a trailing token of Latin letters is dropped. On a total line the total is the last amount of the line (`parse_total`); a lone label works as before.
3. **A multiplier glued between two amounts** (`50.00x1.000`) splits into three tokens, but only when the left part is an amount with kopecks, so a pack size in a name (`1*8РУЛ`) does not split.
4. **`ж` as a multiplier.** OCR reads `×` as `ж`; it joins `MULTIPLIERS`.
5. **The label `К оплате`.** It joins `TOTAL_LABELS` and counts as payable.
6. **The quantity printed first** (`1.000 * 1.49 1.49`). Between the two operands of a multiplier the one with exactly two decimals is the price and the other the quantity. When both or neither fit, the first stays the price, as today.
7. **No unit price on the line** (`4810000000000 x1.000 1.69`). A tail of `quantity total` is an item; the unit price is the total divided by the quantity, rounded to kopecks. A quantity of zero is no item.
8. **A unit before the multiplier** (`шт×1.000`, `кг*0.742`). `parse_quantity` drops a letter prefix that stands before the multiplier.

## Rules out of the mandatory requisites

9. **A discount line under an item in any wording.** The line starts with `скидк` and ends with an amount; a trailing minus is the sign of the discount. An item line is never a discount, or an item named `Скидка дня` becomes one. `ИТОГО СКИДКА …` and a line without an amount at its end stay out, as the tests pin.
10. **Card payment in new wordings.** The stem `безналичн` on a line without a zero amount is a card payment. A line with the stem `карт` and a token equal to the total is a card payment. The two signals that exist (`картой`, `БАНК.КАРТА`) stay as they are.
11. **Names that wrap over two or three lines** in the layout `code / name / price`. In `State::ExpectPrice` the lines without a price join the name, up to three.
    - A boundary before the price (a digit line, an item line, a document line, a column header, the end of the region) leaves a block without a price; parsing goes on from that line.
    - More than three lines make the block junk, and it is dropped.
    - The error is deferred: `cannot parse price line for item '<name and lines>'` is returned only when the items sum differs from the total.
12. **A digit line without a name.** In `State::ExpectName`, when the next line is an item line with a code of its own, the digit line is dropped.
13. **A unit tail line after an item** (`1кг`). In `State::ExpectDiscount` it is dropped and does not join the next item's name.
14. **A discount printed once at the bottom.** The lines after the first total label that start with `скидк` and end with an amount are summed and subtracted from the last item, and only when the items sum then equals the total. Otherwise the error is `receipt total mismatch`, as today.

## Dropped from the first draft: no sample

- Dates in the ISO form and with slashes, the repair of look-alike characters in dates, the label `ВСЕГО`.
- An item without a printed quantity (`price total`, `price quantity total`), a unit as a token of its own, `1шт.`. Every Belarusian sample prints the quantity, and `code price total` is pinned as no item line.
- A guard against thousand separators, the seller and the УНП, a unique identifier on a line of its own, a VAT suffix on item lines.

## Tests

New tests go into the same `#[cfg(test)] mod tests`, with invented shops, items and values only.

| Rules | Test |
|---|---|
| 1, 5 | a receipt with `=price *quantity =total` and the label `ИТОГО К ОПЛАТЕ:`; `total_label("К оплате: …")` |
| 2 | a total and item lines that end with a currency code |
| 3, 10 | a glued `price×quantity =total`, paid cashless; `1*8РУЛ` in a name does not split |
| 4 | `parse_quantity("ж1.000")` |
| 6 | `split_price_tail("2 * 1.49 2.98")` gives the price 1.49 and the quantity 2; an ambiguous line keeps the first number as the price |
| 7 | `split_price_tail("4810000000000 х0.500 1.50")` gives the unit price 3.00 |
| 8 | `parse_quantity("шт×1.000")`, `parse_quantity("кг*0.742")` |
| 9, 14 | a long discount label with a trailing minus; a discount at the bottom; a discount at the bottom that does not add up is an error |
| 10 | `банковская карта <total>` is a card payment; a card word without the total stays cash |
| 11, 12 | a name over three lines; a digit line in the header before an item with its own code; `test_parse_receipt_bad_price_line_names_item` passes unchanged |
| 13 | the tail `1кг` stays out of the next item's name |

The live check `live_ocr_real_photos_parse`:

- `is_real_photo_name` also takes `content_*.jpg`;
- a new `KNOWN_REFUSALS` lists the photos that must stay refusals for any `BadRequest` reason, printed as `refused as expected`;
- `EXPECTED_REFUSALS` keeps its meaning: refused with `no unique id`.

## Steps

- [x] 0. Issue #58 and the branch.
- [x] 1. This plan in the repository.
- [x] 2. The thirteen samples, committed by the user in `5ce7fd0`. The agent's own `git add` of them was denied by the permission check, so the step was left to the user.
- [x] 3. Stage A, rules 1–5: `check10` and `check16` import. Rules 3 and 4 went to stage B, where the sample that needs them is.
- [x] 4. Stage B, rules 3–8: `check12` imports, and the tails of item lines. `check13` now reads its items and is refused by `no unique id`, the true reason for a receipt of 2017.
- [x] 5. Stage C, rules 11–13: names and blocks. The error of a block without a price now carries the block's lines with single spaces.
- [x] 6. Stage D, rules 9, 10, 14: discounts and payment.
- [x] 7. The live check: `KNOWN_REFUSALS`, `content_*`.
- [x] 8. `CLAUDE.md` (Gotchas, New Receipt Layout, and the line about fixtures in Testing) and `README.md` (the Receipts section, the fixtures tree, the test counts).
- [x] 9. Move this plan to `docs/plans/completed/`, open the PR.

After every stage: the new test is red before its rule exists, `cargo test --lib receipt_service` is green, and the box is ticked in a commit.

## After the review

The whole-branch review found one critical and six important issues. They are fixed on the branch; the rules above stay as they were written.

- Rule 10 is narrower and more precise than written. The card words (`безналичн`, `карт` with the total) are read from the first total label on only: a single-item receipt carries its total on the item's own line, and an item called `Картофель` made a cash receipt read as paid by card. A line with `безналичн` counts unless the first amount after the word is zero.
- Rule 7 divides with `checked_div`, and the bottom discount of rule 14 is added with `checked_add`: an amount outside the `Decimal` range is no item and no discount, not a panic.
- Rule 12 is broader than written: the digit line is dropped before any item line that carries text, with or without a code of its own. On the layout `code / name and price on one line` the code is lost; the name and the amounts are right.
- Rule 11: a receipt whose only block never got its price is refused with `cannot parse price line for item '…'`, as it is when the items do not add up.
- Left as they are, for the owner to decide: rule 6 swaps an integer price with a two-decimal quantity (`3 x 0.50 1.50`); a bottom discount larger than the last item makes its line total negative; a name longer than four lines imports by its last line only, without a code; a discount line with a glued amount or a currency code (`Скидка-0.06`, `Скидка 0.45 BYN`) is not read.

## Verification

- `cargo clippy` is clean.
- `cargo test`: every existing test passes unchanged, the new ones are added.
- `cargo test ocr -- --ignored`: `check5`–`check9` pass as before; `check10`, `check12` and `check16` import with the right items sum; the other new photos print `refused as expected`.
- For every new rule a wrong reading ends in an error, never in an import.
- Before a commit: the leak check — the tokens of the added lines of the diff against the engine output of every personal photo (`check5`–`check9`), intersected with `grep -F -x -f`.
- `git status`: the new samples are committed, the personal photos `check5`–`check9` are untracked.

Results: `cargo clippy --all-targets` shows only the warning that `main` already has (`items_after_test_module` in `src/cli.rs`); `cargo test` passes 285 unit and 62 integration tests; `cargo test ocr -- --ignored` passes 6 + 2: `check10`, `check12` and `check16` import, the other ten public samples are `refused as expected`; the leak check shares generic receipt vocabulary only.

## Out of scope

- The OCR engine (tilt and row grouping), the database schema, the models, new dependencies, the web UI.
- Reconciling the total against other lines of the receipt (decision 3), and receipts in another currency (decision 4).
- Thousand separators (`1 299,00`): such a receipt imports a thousand less today. It is a known defect without a sample and deserves a task of its own.
- The unit price is taken as printed: there is no check of `price × quantity = line total`, because a store may print the line total with the discount already taken off.
- A payment split between cash and card reads as cash when the card line is not recognized.
