# Receipt photo parser (stage 2) — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

Issue: teremo4ek/detally#48 · Branch: `feature/48-receipt-photo-ocr`

**Goal:** A photo of a receipt in the layout the real samples use imports end to end (line items, discount, card payment), and two photos of one receipt are recognized as one receipt because the fiscal id comes from the QR code.

**Architecture:** The existing line-oriented state machine in `receipt_service::parse_receipt` learns the third layout in place: a price line may carry the item's code, an item's name is every line collected since the last boundary, and separator lines are skipped. The OCR engine additionally decodes QR codes and prints each payload as a `QR <payload>` line after the text; `find_receipt_uid` prefers such a payload over the printed `УИ`, which OCR misreads in look-alike characters.

**Tech Stack:** Rust (std only, no new crates), Swift with Vision (`VNDetectBarcodesRequest`), ImageMagick and CoreImage to generate the committed fixtures.

**Spec:** `docs/superpowers/specs/2026-12-13-receipt-photo-ocr-design.md` (section "Stage 2")

## Global Constraints

- No new Rust dependencies. `cargo test` passes offline on a machine without the engine. The real engine runs only in `#[ignore]`d tests whose names contain `ocr`: `cargo test ocr -- --ignored`.
- Nothing from the real photos (`tests/fixtures/check5.HEIC`, `check6.jpg`: store, cashier, fiscal id, purchase lines, date, total, recognized text) goes into a committed file. Committed fixtures are synthetic. Stage files by name; never `git add -A` (stray `check.png` in the repository root).
- The two existing layouts (Euroopt PDF, Соседи HTML) parse exactly as before: no pre-existing test is edited.
- Code style from CLAUDE.md: no comments unless the WHY is non-obvious, no docstrings, no dead code.
- The engine contract stays neutral (another OS drops its own executable at the same path) and the engine reads stdin to the end before writing more than a pipe buffer.
- A manual CLI check runs with a temporary `DATABASE_URL`, never against the real database.

## Review Focus

1. Existing layouts are untouched — every pre-existing parser and fixture test stays as it is and green (`cargo test`).
2. An integer price without a decimal point (`5 x2 10`) stays a codeless price line, and `ДОКТОР` in a product name is not the document line — `test_parse_coded_price_line`, `test_parse_receipt_name_starts_after_document_line` (Task 1).
3. A QR payload that is not a plain identifier (a link, a short code, one with spaces, one longer than 40 characters) never becomes the fiscal id — `test_find_receipt_uid_rejects_qr_payload_that_is_not_an_id` (Task 2).
4. Two photos of one receipt are one receipt — `test_import_receipt_text_misread_uid_dedups_by_qr` (Task 2), `live_ocr_real_photos_parse` (Task 3), and the manual CLI check in Task 4.
5. No personal data in the diff — Task 4 Step 4 greps `git diff main` for the real store, cashier, fiscal id, date and total.

---

### Task 1: Parser rules for the photo-only layout

**Files:**
- Create: `tests/fixtures/multiline_receipt.txt`
- Modify: `src/common/services/receipt_service.rs` (`MULTIPLIERS`, `State`, `idle_state`, `parse_receipt`, new `parse_coded_price_line`, `is_document_line`, `is_rule_line`, `is_paid_by_card`, `mod tests`)

**Interfaces:**
- Produces: `fn parse_coded_price_line(line: &str) -> Option<(String, Decimal, Decimal, Decimal)>` — the code, then what `parse_price_line` returns.
- Produces: `const MULTILINE_RECEIPT_TEXT: &str` in `mod tests`, the committed fixture text.

- [ ] **Step 1: Create `tests/fixtures/multiline_receipt.txt`** — the layout of the real samples with fictional data only, ending with one newline:

```
ООО "ТЕСТТОРГ"
г. Минск, ул. Примерная, 1
УНП 100000000                РН СККО 100000005
ПЛАТЕЖНЫЙ ДОКУМЕНТ
N ДОК. 00005
Паста зубная мятная, отбеливающая,
75 мл
4620000000001 3.20 x1.000 3.20
Скидка -0.50
Гель для стирки концентрат,
аромат лаванды, 1 л
4620000000002 7.20 x2.000 14.40
-
ИТОГО 17.10
-
ИТОГО К ОПЛАТЕ 17.10
ИТОГО СКИДКА -0.50
БАНК.КАРТА 17.10
Кассир: Иванова Анна Петровна 05.12.2026 10:15:30
УИ 0000000000000000000000A5
ЧЕК: 1.1.58
05-12-2026 10:15
```

- [ ] **Step 2: Write the failing tests** in `mod tests`, next to `test_parse_price_line_accepts_star`

```rust
const MULTILINE_RECEIPT_TEXT: &str = include_str!("../../../tests/fixtures/multiline_receipt.txt");

#[test]
fn test_parse_multiline_receipt() {
    let receipt = parse_receipt(MULTILINE_RECEIPT_TEXT).unwrap();
    assert_eq!(receipt.items.len(), 2);
    let codes: Vec<&str> = receipt.items.iter().map(|i| i.code.as_str()).collect();
    assert_eq!(codes, vec!["4620000000001", "4620000000002"]);
    assert_eq!(
        receipt.items[0].name,
        "Паста зубная мятная, отбеливающая, 75 мл"
    );
    assert_eq!(
        receipt.items[1].name,
        "Гель для стирки концентрат, аромат лаванды, 1 л"
    );
    assert_eq!(receipt.items[0].unit_price, dec!(3.20));
    assert_eq!(receipt.items[0].quantity, dec!(1.000));
    assert_eq!(receipt.items[0].discount, dec!(-0.50));
    assert_eq!(receipt.items[0].total, dec!(2.70));
    assert_eq!(receipt.items[1].unit_price, dec!(7.20));
    assert_eq!(receipt.items[1].quantity, dec!(2.000));
    assert_eq!(receipt.items[1].discount, Decimal::ZERO);
    assert_eq!(receipt.items[1].total, dec!(14.40));
    assert_eq!(receipt.total, dec!(17.10));
    assert_eq!(receipt.date, NaiveDate::from_ymd_opt(2026, 12, 5).unwrap());
    assert_eq!(receipt.account, Account::PaymentCard);
    assert_eq!(receipt.fiscal_id, "0000000000000000000000A5");
}

#[test]
fn test_parse_multiline_receipt_cash() {
    let text = MULTILINE_RECEIPT_TEXT.replace("БАНК.КАРТА", "НАЛИЧНЫМИ");
    let receipt = parse_receipt(&text).unwrap();
    assert_eq!(receipt.account, Account::Cash);
}

#[test]
fn test_parse_receipt_bank_card_dot_variants() {
    for payment in ["БАНК,КАРТА", "БАНК. КАРТА", "БАНК КАРТА", "БАНК-КАРТА"] {
        let text = MULTILINE_RECEIPT_TEXT.replace("БАНК.КАРТА", payment);
        let receipt = parse_receipt(&text).unwrap();
        assert_eq!(receipt.account, Account::PaymentCard, "{payment}");
    }
    let text = MULTILINE_RECEIPT_TEXT.replace("БАНК.КАРТА 17.10", "Карта \"Еплюс\"");
    let receipt = parse_receipt(&text).unwrap();
    assert_eq!(receipt.account, Account::Cash);
}

#[test]
fn test_parse_receipt_total_label_case_insensitive() {
    let text = MULTILINE_RECEIPT_TEXT.replace("ИТОГО К ОПЛАТЕ", "иТоГО К ОПЛАТЕ");
    let receipt = parse_receipt(&text).unwrap();
    assert_eq!(receipt.total, dec!(17.10));
}

#[test]
fn test_parse_receipt_name_starts_after_document_line() {
    let text = "ООО \"ТЕСТТОРГ\"\nУНП 100000000 РН СККО 100000005\n-\nПЛАТЕЖНЫЙ ДОКУМЕНТ\nN ДОК. 00005\n-\nСироп ДОКТОР МОМ\nот кашля 200мл\n-\n4620000000003 5.00 x1.000 5.00\n-\nИТОГО К ОПЛАТЕ 5.00\n05.12.2026 10:15\nУИ 0000000000000000000000B5\n";
    let receipt = parse_receipt(text).unwrap();
    assert_eq!(receipt.items.len(), 1);
    assert_eq!(receipt.items[0].name, "Сироп ДОКТОР МОМ от кашля 200мл");
}

#[test]
fn test_parse_receipt_coded_price_line_without_name_is_dropped() {
    let text = "N ДОК. 00005\n4620000000001 3.20 x1.000 3.20\nИТОГО К ОПЛАТЕ 3.20\n05.12.2026 10:15\nУИ 0000000000000000000000B5\n";
    let err = parse_receipt(text).unwrap_err();
    assert!(err.to_string().contains("no items"));
}

#[test]
fn test_parse_coded_price_line() {
    let expected = Some(("4620000000001".to_string(), dec!(3.20), dec!(1.000), dec!(3.20)));
    assert_eq!(parse_coded_price_line("4620000000001 3.20 x1.000 3.20"), expected);
    assert_eq!(parse_coded_price_line("4620000000001 3.20 x 1.000 3.20"), expected);
    assert_eq!(parse_coded_price_line("5 x2 10"), None);
    assert_eq!(parse_coded_price_line("1.39 *1.000 1.39"), None);
    assert_eq!(parse_price_line("5 x2 10"), Some((dec!(5), dec!(2), dec!(10))));
}

#[test]
fn test_parse_price_line_accepts_multiplication_sign() {
    assert_eq!(
        parse_price_line("7.20 ×2.000 14.40"),
        Some((dec!(7.20), dec!(2.000), dec!(14.40)))
    );
    assert_eq!(
        parse_price_line("7.20 × 2.000 14.40"),
        Some((dec!(7.20), dec!(2.000), dec!(14.40)))
    );
}
```

- [ ] **Step 3: Run them to verify they fail**

Run: `cargo test --lib receipt_service::tests::test_parse_multiline_receipt`
Expected: FAIL — `called `Result::unwrap()` on an `Err` value: BadRequest("no items found in receipt")`. The file does not compile yet (`parse_coded_price_line` not found) until Step 4.

- [ ] **Step 4: Implement** in `receipt_service.rs`

- `const MULTIPLIERS: [&str; 6] = ["х", "Х", "x", "X", "*", "×"]`.
- `parse_coded_price_line`: `split_once(' ')`, the first part must pass `is_item_code`, the rest goes through the unchanged `parse_price_line`. The rest not being a price line is what keeps `5 x2 10` codeless.
- `State::Idle(Vec<String>)`. In `idle_state(line, name_lines)`: item code → `ExpectName` (as today); then a coded price line, falling back to `parse_price_line` on the whole line. With a code, the name is all buffered lines joined by one space (names wrap in this layout); codeless, only the last buffered line (Соседи prints a rule and a column header above the first name). No name at all → `Idle(vec![])`, the stray-line rule that exists today. Otherwise the line is pushed.
- `is_document_line(line)`: lowercased `match_indices("док")` where neither the char before nor the char after is a letter. In the `State::Idle` arm of `parse_receipt` it yields `State::Idle(Vec::new())`.
- `is_rule_line(line)`: no `char::is_alphanumeric`; skipped next to empty lines at the top of the loop.
- Total line: lowercased line contains `итого к оплате`.
- `is_paid_by_card(text)`: lowercased text contains `картой` (as today), or a lowercased line without `' ' | '.' | ',' | ';' | ':' | '-'` contains `банккарта` (`банк` + `карта`).

- [ ] **Step 5: Run the tests**

Run: `cargo test --lib receipt_service`
Expected: PASS, all tests.

- [ ] **Step 6: Commit**

```bash
git add tests/fixtures/multiline_receipt.txt src/common/services/receipt_service.rs
git commit -m "Parse the photo-only receipt layout with wrapped names and coded price lines"
```

---

### Task 2: Fiscal id from the QR code

**Files:**
- Modify: `tools/detally-ocr/main.swift`
- Modify: `src/common/services/receipt_service.rs` (`find_receipt_uid`, `mod tests`)
- Create (generated, committed): `tests/fixtures/multiline_qr.png`, `tests/fixtures/multiline_photo.png`

**Interfaces:**
- Consumes: `MULTILINE_RECEIPT_TEXT` (Task 1).
- Produces: engine stdout — the text lines, then one `QR <payload>` line per decoded QR code.
- Produces: `const QR_PREFIX: &str = "QR "`.

- [ ] **Step 1: Generate the fixtures**

QR for the fixture id with CoreImage (no install; the brew ImageMagick has no QR coder):

```sh
swift -e '
import Foundation
import CoreImage
import AppKit
let filter = CIFilter(name: "CIQRCodeGenerator")!
filter.setValue(Data("0000000000000000000000A5".utf8), forKey: "inputMessage")
filter.setValue("M", forKey: "inputCorrectionLevel")
let image = filter.outputImage!.transformed(by: CGAffineTransform(scaleX: 12, y: 12))
let cg = CIContext().createCGImage(image, from: image.extent)!
let png = NSBitmapImageRep(cgImage: cg).representation(using: .png, properties: [:])!
try! png.write(to: URL(fileURLWithPath: "tests/fixtures/multiline_qr.png"))'
```

The photo is the fixture text rendered by ImageMagick with the QR under it:

```sh
magick \( -background white -fill black -font /System/Library/Fonts/Menlo.ttc -pointsize 28 -interline-spacing 12 label:@tests/fixtures/multiline_receipt.txt -bordercolor white -border 40 \) \
       \( tests/fixtures/multiline_qr.png -filter point -resize 280x280 -bordercolor white -border 30 \) \
       -background white -gravity center -append tests/fixtures/multiline_photo.png
```

- [ ] **Step 2: Write the failing tests** in `mod tests`

```rust
#[test]
fn test_find_receipt_uid_prefers_qr_payload() {
    let text = "УИ O00OOOOOOOOOOOOOOOOOOOOOA5\nQR 0000000000000000000000A5\n";
    assert_eq!(
        find_receipt_uid(text).as_deref(),
        Some("0000000000000000000000A5")
    );
}

#[test]
fn test_find_receipt_uid_rejects_qr_payload_that_is_not_an_id() {
    for payload in ["https://example.invalid/check", "PROMO2026", "0000 0000 0000 0000"] {
        let text = format!("УИ 0000000000000000000000A5\nQR {payload}\n");
        assert_eq!(
            find_receipt_uid(&text).as_deref(),
            Some("0000000000000000000000A5"),
            "{payload}"
        );
    }
    let too_long = format!("QR {}\n", "A".repeat(41));
    assert_eq!(find_receipt_uid(&too_long), None);
}

#[test]
fn test_find_receipt_uid_qr_without_printed_id() {
    let text = "ЧЕК: 1.1.58\nQR 0000000000000000000000A5\n";
    assert_eq!(
        find_receipt_uid(text).as_deref(),
        Some("0000000000000000000000A5")
    );
}

#[tokio::test]
async fn test_import_receipt_text_misread_uid_dedups_by_qr() {
    let (state, user_id) = registered_state().await;
    let text = format!("{MULTILINE_RECEIPT_TEXT}QR 0000000000000000000000A5");
    let misread = text.replace("УИ 0000000000000000000000A5", "УИ O00OOOOOOOOOOOOOOOOOOOOOA5");
    let first = import_receipt_text(&state, user_id, &text).await.unwrap();
    let second = import_receipt_text(&state, user_id, &misread).await.unwrap();
    assert_eq!(first.status, ReceiptStatus::Pending);
    assert_eq!(second.status, ReceiptStatus::Duplicate);
    assert_eq!(count_receipts(&state).await, 1);
}

#[tokio::test]
#[ignore = "needs the built detally-ocr engine (macOS)"]
async fn live_ocr_multiline_photo_parses_and_imports() {
    let image = include_bytes!("../../../tests/fixtures/multiline_photo.png");
    let text = extract_image_text(image).unwrap();
    assert_eq!(text.lines().last(), Some("QR 0000000000000000000000A5"));
    let receipt = parse_receipt(&text).unwrap();
    assert_eq!(receipt.items.len(), 2);
    assert_eq!(receipt.items[0].code, "4620000000001");
    assert!(receipt.items[0].name.starts_with("Паста зубная мятная, отбеливающая,"));
    assert!(receipt.items[0].name.ends_with("75 мл"));
    assert_eq!(receipt.items[0].total, dec!(2.70));
    assert_eq!(receipt.items[1].quantity, dec!(2.000));
    let sum: Decimal = receipt.items.iter().map(|i| i.total).sum();
    assert_eq!(sum, dec!(17.10));
    assert_eq!(receipt.date, NaiveDate::from_ymd_opt(2026, 12, 5).unwrap());
    assert_eq!(receipt.account, Account::PaymentCard);
    assert_eq!(receipt.fiscal_id, "0000000000000000000000A5");

    let (state, user_id) = registered_state().await;
    let report = import_receipt_text(&state, user_id, &text).await.unwrap();
    assert_eq!(report.status, ReceiptStatus::Pending);
    assert_eq!(report.item_count, 2);
}
```

- [ ] **Step 3: Run them to verify they fail**

Run: `cargo test --lib receipt_service::tests::test_find_receipt_uid` and `cargo test --lib test_import_receipt_text_misread_uid_dedups_by_qr`
Expected: FAIL — the printed id comes back and the second import is `Pending`.

Run: `cargo test --lib live_ocr_multiline -- --ignored`
Expected: FAIL — the engine prints no `QR` line yet.

- [ ] **Step 4: Implement**

`main.swift`: a `VNDetectBarcodesRequest` with `symbologies = [.qr]`, performed in the same `VNImageRequestHandler` as the text request; after the text rows, one `print("QR \(payload)")` per `payloadStringValue`. `no text recognized` (exit 3) stays decided by the text rows alone. Rebuild:

```sh
swiftc -O tools/detally-ocr/main.swift -o tools/detally-ocr/detally-ocr
```

`find_receipt_uid`: the first line whose `strip_prefix(QR_PREFIX)` payload, trimmed, is 16..=40 bytes of `is_ascii_alphanumeric`; `.or_else` the existing printed-line lookup.

- [ ] **Step 5: Run the tests**

Run: `cargo test --lib receipt_service` and `cargo test --lib ocr -- --ignored`
Expected: PASS, all tests.

- [ ] **Step 6: Commit**

```bash
git add tools/detally-ocr/main.swift src/common/services/receipt_service.rs tests/fixtures/multiline_qr.png tests/fixtures/multiline_photo.png
git commit -m "Take the fiscal id from the receipt's QR code"
```

---

### Task 3: Local harness for the real photos

**Files:**
- Modify: `src/common/services/receipt_service.rs` (`mod tests`)

**Interfaces:**
- Consumes: `looks_like_image`, `extract_image_text`, `parse_receipt`.

- [ ] **Step 1: Add the test** in `mod tests`, next to the other `live_ocr_*` tests

```rust
#[test]
#[ignore = "needs the built detally-ocr engine (macOS) and the gitignored real photos"]
fn live_ocr_real_photos_parse() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut photos: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.file_name().is_some_and(is_real_photo_name))
        .collect();
    photos.sort();
    let mut failures = Vec::new();
    for path in photos {
        let bytes = std::fs::read(&path).unwrap();
        if !looks_like_image(&bytes) {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy();
        match extract_image_text(&bytes).and_then(|text| parse_receipt(&text)) {
            Ok(receipt) => println!(
                "{name}: {} items, total {}, date {}, id {}",
                receipt.items.len(),
                receipt.total,
                receipt.date,
                receipt.fiscal_id
            ),
            Err(e) => failures.push(format!("{name}: {e}")),
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

fn is_real_photo_name(name: &OsStr) -> bool {
    name.to_str()
        .and_then(|name| name.strip_prefix("check"))
        .and_then(|rest| rest.split('.').next())
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}
```

- [ ] **Step 2: Run it**

Run: `cargo test --lib live_ocr_real_photos -- --ignored --nocapture`
Expected: one line per real photo in `tests/fixtures`; both parse, with the same total, date and fiscal id (the QR payload). The printed lines are personal data: they are looked at, never copied into a committed file.

- [ ] **Step 3: Commit**

```bash
git add src/common/services/receipt_service.rs
git commit -m "Check every real receipt photo with one ignored test"
```

---

### Task 4: README, CLAUDE.md, design limits

**Files:**
- Modify: `README.md`
- Modify: `CLAUDE.md`
- Modify: `docs/superpowers/specs/2026-12-13-receipt-photo-ocr-design.md`

- [ ] **Step 1: README**

- Receipts section: three layouts are understood (Euroopt PDF, Соседи HTML, the photo layout with a coded price line under a wrapped name); the fiscal id of a photo comes from its QR code when it decodes; the engine prints `QR <payload>` lines after the text. Replace the "work in progress" sentence.
- Project structure: `multiline_receipt.txt`, `multiline_qr.png`, `multiline_photo.png`.
- Testing: the real counts from `cargo test`, and the harness line `cargo test ocr -- --ignored -- --nocapture` for the real photos.

- [ ] **Step 2: CLAUDE.md**

- Architecture, the OCR engine bullet: the contract now ends with `QR <payload>` lines.
- Testing: the new fixtures and how they are generated; `live_ocr_real_photos_parse` runs over whatever real photos sit in `tests/fixtures`.
- Gotchas: the decisions of the spec's "Stage 2" section.

- [ ] **Step 3: Design spec**

- "Known limits": drop the two bullets that stage 2 fixes; add that anything printed between the document line and the first item lands in the first item's name, that a wrapped name whose continuation line is digits alone is taken for an item code, and that keywords are matched literally apart from case.
- "Left for later": stage 3 only.

- [ ] **Step 4: Verify**

Run: `cargo clippy && cargo test && cargo test ocr -- --ignored`
Expected: no clippy warnings; `cargo test` green with the `live_ocr_*` tests ignored; the live run `8 passed`.

Run, local only:

```sh
rm -f /tmp/detally_parser_check.db
printf '2\ndebug@example.com\ndebug123\nupload tests/fixtures/check6.jpg\nreceipts\nupload tests/fixtures/check5.HEIC\nexit\n' \
  | DATABASE_URL=sqlite:///tmp/detally_parser_check.db cargo run -- cli
rm -f /tmp/detally_parser_check.db
```

Expected: `No matching expense for receipt … — saved as pending…`, a `receipts` table with one row, then `Receipt already uploaded: … (still pending)`. The real date and total belong to a real purchase and stay out of committed docs.

Run: `git diff main | grep -i -F -e <real store> -e <real cashier> -e <real fiscal id> -e <real date> -e "<real total> BYN"`
Expected: no output (the values are read off the local OCR output and typed into the command only).

Run: `git status --short`
Expected: only `check.png` untracked.

- [ ] **Step 5: Commit**

```bash
git add README.md CLAUDE.md docs/superpowers/specs/2026-12-13-receipt-photo-ocr-design.md docs/plans/2026-12-13-receipt-photo-parser.md
git commit -m "Document the photo-only receipt layout and QR fiscal id"
```

## Progress

| Task | Commit | Result |
| ---- | ------ | ------ |
| 1    | `76c1c52` | `cargo test --lib receipt_service` — 58 passed, 4 ignored |
| 2    | `5347007` | `cargo test --lib receipt_service` (62 passed, 5 ignored) + `cargo test --lib ocr -- --ignored` (5 passed) |
| 3    | `b6aadfe` | `cargo test --lib live_ocr_real_photos -- --ignored` — 1 passed |
| 4    | (final commit) | `cargo clippy` clean; `cargo test` 207 unit + 57 integration passed; `cargo test ocr -- --ignored` 8 passed; local CLI dedup check passed |
