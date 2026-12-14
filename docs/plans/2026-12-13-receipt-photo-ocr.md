# Receipt photo import (stage 1) — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

Issue: teremo4ek/detally#48 · Branch: `feature/48-receipt-photo-ocr`

**Goal:** `upload <photo>` imports JPEG, PNG, HEIC and WebP receipts through the existing receipt pipeline, and the OCR engine can be swapped for Linux without touching Rust.

**Architecture:** A Swift program in `tools/detally-ocr/` (macOS Vision) turns image bytes on stdin into text lines on stdout. `import_bytes` sniffs image magic after PDF and before HTML, calls the engine through an injectable closure, and hands the text to the unchanged `import_receipt_text`.

**Tech Stack:** Rust with std `process::Command` (no new crates), Swift with Vision and ImageIO, `/bin/sh` scripts as test stubs.

**Spec:** `docs/superpowers/specs/2026-12-13-receipt-photo-ocr-design.md`

## Global Constraints

- No new Rust dependencies.
- Nothing is installed system-wide and nothing is looked up on `PATH` for the engine. It is built into `tools/detally-ocr/` and run by its project path.
- `cargo test` passes offline on a machine without the engine. The real engine runs only in `#[ignore]`d tests whose names contain `ocr`: `cargo test ocr -- --ignored`.
- Errors go through `AppError`. Missing program → `Internal`; failed exit, non-UTF-8 output, broken stdin → `BadRequest`.
- Code style from CLAUDE.md: no comments unless the WHY is non-obvious, no docstrings, no dead code.
- Never commit `tests/fixtures/check5.HEIC`, `tests/fixtures/check6.jpg` (real receipts with personal data), the built engine, or the stray `check.png` in the repository root. Stage files by name.
- A manual CLI check runs with a temporary `DATABASE_URL`, never against the real database.

## Review Focus

1. A portrait phone photo (pixels stored sideways, EXIF orientation 6) must come out as upright text → `live_ocr_photo_fixture_rotated_imports` (Task 2), plus the manual check in Task 1 Step 8 on `check5.HEIC`. The plan first said no fixture could be committed; the final review showed that a rotated fixture with a spliced-in EXIF tag is three commands away, so it was added.
2. A photo with no readable text (blank, blurred, wrong crop) → `BadRequest` naming "no text recognized", nothing stored → `live_ocr_blank_image_is_bad_request` (Task 2), `test_import_bytes_image_ocr_error_writes_nothing` (Task 3).
3. A corrupt or truncated image → `BadRequest` carrying the engine's message → `live_ocr_corrupt_image_is_bad_request` (Task 2).
4. The engine is not built → `Internal` naming `tools/detally-ocr/detally-ocr`, so the user knows what to build → `test_run_text_extractor_missing_program_is_internal` (Task 2).
5. Any other image format or binary (GIF, TIFF, BMP) is not sniffed as an image. It falls to the CSV branch and its "CSV file must be UTF-8" error. This is a deliberate limit, pinned by the negatives of `test_looks_like_image` (Task 2) and documented in the README (Task 5).

---

### Task 1: OCR engine and photo fixtures

**Files:**
- Create: `tools/detally-ocr/main.swift`
- Create (generated, committed): `tests/fixtures/check_photo.png`, `tests/fixtures/blank.png`
- Create (built, not committed): `tools/detally-ocr/detally-ocr`
- Modify: `.gitignore`

**Interfaces:**
- Produces: executable `tools/detally-ocr/detally-ocr`. Image bytes on stdin, text lines on stdout. Exit `0` on success, `2` cannot decode image, `3` no text recognized, `4` recognition failed; the message is on stderr.
- Produces: `tests/fixtures/check_photo.png`, the text of `check.pdf` rendered as an image (УИ `0000000000000000000000A1`, 4 items, total `11.51`).
- Produces: `tests/fixtures/blank.png`, a 4×4 white image.

- [ ] **Step 1: Write `tools/detally-ocr/main.swift`**

```swift
import Foundation
import ImageIO
import Vision

struct Fragment {
    let x: CGFloat
    let y: CGFloat
    let height: CGFloat
    let text: String
}

func fail(_ code: Int32, _ message: String) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(code)
}

let data = (try? FileHandle.standardInput.readToEnd()) ?? Data()
guard let source = CGImageSourceCreateWithData(data as CFData, nil),
      let image = CGImageSourceCreateImageAtIndex(source, 0, nil) else {
    fail(2, "cannot decode image")
}

// boxes come back for the upright image only when the EXIF rotation is passed along
let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any]
let rawOrientation = (properties?[kCGImagePropertyOrientation] as? NSNumber)?.uint32Value ?? 1
let orientation = CGImagePropertyOrientation(rawValue: rawOrientation) ?? .up

let request = VNRecognizeTextRequest()
request.recognitionLevel = .accurate
// correction rewrites product names, item codes and the fiscal id
request.usesLanguageCorrection = false
request.recognitionLanguages = ["ru-RU", "en-US"]
// small print on a long receipt shot from a distance is below the default 1/32 cut-off
request.minimumTextHeight = 0

let handler = VNImageRequestHandler(cgImage: image, orientation: orientation, options: [:])
do {
    try handler.perform([request])
} catch {
    fail(4, "recognition failed: \(error)")
}

// Vision returns one fragment per column in arbitrary order: rebuild the printed lines
let observations = (request.results ?? []).sorted { $0.boundingBox.midY > $1.boundingBox.midY }
var rows: [[Fragment]] = []
var rowY: [CGFloat] = []
var rowH: [CGFloat] = []
for observation in observations {
    guard let candidate = observation.topCandidates(1).first else { continue }
    let box = observation.boundingBox
    let fragment = Fragment(x: box.minX, y: box.midY, height: box.height, text: candidate.string)
    if let last = rows.indices.last, abs(fragment.y - rowY[last]) < 0.5 * min(fragment.height, rowH[last]) {
        rows[last].append(fragment)
        rowY[last] = (rowY[last] + fragment.y) / 2
        rowH[last] = min(rowH[last], fragment.height)
    } else {
        rows.append([fragment])
        rowY.append(fragment.y)
        rowH.append(fragment.height)
    }
}
if rows.isEmpty {
    fail(3, "no text recognized")
}

for row in rows {
    print(row.sorted { $0.x < $1.x }.map(\.text).joined(separator: " "))
}
```

- [ ] **Step 2: Confirm the engine does not exist yet**

Run: `tools/detally-ocr/detally-ocr < /dev/null`
Expected: `no such file or directory: tools/detally-ocr/detally-ocr`

- [ ] **Step 3: Build it into the tools folder**

Run: `swiftc -O tools/detally-ocr/main.swift -o tools/detally-ocr/detally-ocr`
Expected: no output; `tools/detally-ocr/detally-ocr` exists.

- [ ] **Step 4: Generate `tests/fixtures/check_photo.png`**

The brew ImageMagick has no font list, hence the explicit font file. Do not render the PDF itself: at its tight line spacing Vision merges each item name with its price line.

Run:
```sh
pdftotext -layout tests/fixtures/check.pdf - | sed 's/[[:space:]]*$//' \
  | magick -background white -fill black -font /System/Library/Fonts/Menlo.ttc \
      -pointsize 28 -interline-spacing 12 label:@- -bordercolor white -border 40 \
      tests/fixtures/check_photo.png
magick identify -format '%wx%h %m %b\n' tests/fixtures/check_photo.png
```
Expected: `1458x3219 PNG`, about 94 KB.

- [ ] **Step 5: Generate `tests/fixtures/blank.png`**

Run: `magick -size 4x4 xc:white tests/fixtures/blank.png`
Expected: the file exists.

- [ ] **Step 6: Check the engine on the fixture**

Run: `tools/detally-ocr/detally-ocr < tests/fixtures/check_photo.png`
Expected: one line per printed line, top to bottom, including exactly these:

```
1263725
Яблоко РБ 1кг
1.16 x 1.072 1.24
2263222
2.99 x1 2.99
704134
3.99 x1 3.99
1855095
3.29 x1 3.29
ИТОГО К ОПЛАТЕ 11.51
ПЛ. КАРТОЙ 11.51
02-11-2026 18:34 000-00-0000000
УИ: 0000000000000000000000A1
```

If a name line merges with its price line, raise `-interline-spacing` by 4 and regenerate before going on.

- [ ] **Step 7: Check the failure paths**

Run: `tools/detally-ocr/detally-ocr < tests/fixtures/blank.png; echo "exit $?"`
Expected: `no text recognized`, then `exit 3`.

Run: `printf '\xFF\xD8\xFF\xE0 not a jpeg' | tools/detally-ocr/detally-ocr; echo "exit $?"`
Expected: `cannot decode image`, then `exit 2`.

- [ ] **Step 8: Check both real photos (local only, never committed, and their text never copied into committed files)**

Run: `tools/detally-ocr/detally-ocr < tests/fixtures/check5.HEIC` and `… < tests/fixtures/check6.jpg`
Expected for both: the header lines first and the date/time lines last, the item name on two lines above its price line, the price on its own line, and a `УИ <hex>` line near the end:

```
ПЛАТЕЖНЫЙ ДОКУМЕНТ
<item name> … (two lines)
<barcode> <price> x1.000 <total>
Скидка -<discount>
ИТОГО К ОПЛАТЕ <total>
БАНК.КАРТА <total>
УИ <24 hex digits>
```

The placeholders stay placeholders: the real values belong to a real purchase.

`check5.HEIC` is the orientation case: its pixels are stored sideways with EXIF orientation 6. Garbled, missing or out-of-order lines there mean the orientation is not passed to Vision. Look-alike digits in the `УИ` (`0`/`O`/`D`, `1`/`B`, `8`/`B`) are expected at this stage (stage 2).

- [ ] **Step 9: Ignore the built engine and the real photos**

Append to `.gitignore`:

```
# built by swiftc from tools/detally-ocr/main.swift
tools/detally-ocr/detally-ocr
# real receipts with personal data: local OCR checks only
tests/fixtures/check5.HEIC
tests/fixtures/check6.jpg
```

Run: `git status --short`
Expected: `check.png`, `docs/`, `tools/` and `tests/fixtures/blank.png` / `check_photo.png` are untracked; `check5.HEIC`, `check6.jpg` and `tools/detally-ocr/detally-ocr` are not listed.

- [ ] **Step 10: Commit**

```bash
git add tools/detally-ocr/main.swift tests/fixtures/check_photo.png tests/fixtures/blank.png .gitignore
git commit -m "Add the macOS Vision OCR engine and photo receipt fixtures"
```

---

### Task 2: Image sniffing and the shared text extractor

**Files:**
- Modify: `src/common/services/receipt_service.rs` (`extract_pdf_text` at the top, `looks_like_html` area, `mod tests`)

**Interfaces:**
- Produces: `fn run_text_extractor(program: &str, args: &[&str], input: &[u8]) -> AppResult<String>` (private)
- Produces: `pub fn looks_like_image(data: &[u8]) -> bool`
- Produces: `pub fn extract_image_text(image: &[u8]) -> AppResult<String>` — runs `tools/detally-ocr/detally-ocr`, path baked from `env!("CARGO_MANIFEST_DIR")`

- [ ] **Step 1: Write the failing tests** in `mod tests` of `receipt_service.rs`

```rust
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

fn temp_script(name: &str, body: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("detally_{name}_{}", Uuid::new_v4()));
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&path, permissions).unwrap();
    path
}

#[test]
fn test_looks_like_image() {
    for image in [
        &b"\xFF\xD8\xFF\xE0\x00\x10JFIF"[..],
        &b"\x89PNG\r\n\x1A\n\x00\x00"[..],
        &b"RIFF\x24\x00\x00\x00WEBPVP8 "[..],
        &b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00"[..],
        &b"\x00\x00\x00\x18ftypmif1\x00\x00\x00\x00"[..],
    ] {
        assert!(looks_like_image(image), "{image:?}");
    }
    for other in [
        &b"%PDF-1.7"[..],
        &b"<!DOCTYPE html>"[..],
        &b"\xEF\xBB\xBFdate,account,category"[..],
        &b"GIF89a"[..],
        &b"RIFF\x24\x00\x00\x00WAVE"[..],
        &b"RIFF"[..],
        &b"\x00\x00\x00\x18ftypisom"[..],
        &b""[..],
    ] {
        assert!(!looks_like_image(other), "{other:?}");
    }
}

#[test]
fn test_run_text_extractor_missing_program_is_internal() {
    let err = run_text_extractor("/nonexistent/detally-ocr", &[], b"image").unwrap_err();
    assert!(
        matches!(err, AppError::Internal(ref msg) if msg.contains("cannot spawn /nonexistent/detally-ocr")),
        "{err:?}"
    );
}

#[test]
fn test_run_text_extractor_failed_exit_is_bad_request() {
    let script = temp_script(
        "failing_ocr",
        "cat > /dev/null\necho 'cannot decode image' >&2\nexit 2",
    );
    let err = run_text_extractor(script.to_str().unwrap(), &[], b"image").unwrap_err();
    std::fs::remove_file(script).unwrap();
    assert!(
        matches!(err, AppError::BadRequest(ref msg) if msg.contains("cannot decode image")),
        "{err:?}"
    );
}

#[tokio::test]
#[ignore = "needs the built detally-ocr engine (macOS)"]
async fn live_ocr_photo_fixture_parses_and_imports() {
    let image = include_bytes!("../../../tests/fixtures/check_photo.png");
    let text = extract_image_text(image).unwrap();
    let receipt = parse_receipt(&text).unwrap();
    assert_eq!(receipt.items.len(), 4);
    let sum: Decimal = receipt.items.iter().map(|i| i.total).sum();
    assert_eq!(sum, dec!(11.51));
    assert_eq!(receipt.date, NaiveDate::from_ymd_opt(2026, 11, 2).unwrap());
    assert_eq!(receipt.account, Account::PaymentCard);
    assert_eq!(receipt.fiscal_id, "0000000000000000000000A1");

    let (state, user_id) = registered_state().await;
    let report = import_receipt_text(&state, user_id, &text).await.unwrap();
    assert_eq!(report.status, ReceiptStatus::Pending);
    assert_eq!(report.item_count, 4);
}

#[test]
#[ignore = "needs the built detally-ocr engine (macOS)"]
fn live_ocr_blank_image_is_bad_request() {
    let err = extract_image_text(include_bytes!("../../../tests/fixtures/blank.png")).unwrap_err();
    assert!(
        matches!(err, AppError::BadRequest(ref msg) if msg.contains("no text recognized")),
        "{err:?}"
    );
}

#[test]
#[ignore = "needs the built detally-ocr engine (macOS)"]
fn live_ocr_corrupt_image_is_bad_request() {
    let err = extract_image_text(b"\xFF\xD8\xFF\xE0 not a jpeg").unwrap_err();
    assert!(
        matches!(err, AppError::BadRequest(ref msg) if msg.contains("cannot decode image")),
        "{err:?}"
    );
}
```

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo test --lib receipt_service::tests::test_looks_like_image`
Expected: FAIL to compile — `cannot find function `looks_like_image``.

- [ ] **Step 3: Implement**

In `receipt_service.rs`, above `extract_pdf_text`:

```rust
const OCR_PROGRAM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tools/detally-ocr/detally-ocr");

fn run_text_extractor(program: &str, args: &[&str], input: &[u8]) -> AppResult<String>
```

It holds the body of today's `extract_pdf_text` with `program` in every message. `extract_pdf_text` becomes `run_text_extractor("pdftotext", &["-layout", "-", "-"], pdf)`. The existing comment about the broken pipe stays with the `write_all` call.

Next to `looks_like_html`:

```rust
pub fn looks_like_image(data: &[u8]) -> bool
fn is_heif(data: &[u8]) -> bool
pub fn extract_image_text(image: &[u8]) -> AppResult<String>
```

`looks_like_image`: JPEG `FF D8 FF`, PNG `89 50 4E 47 0D 0A 1A 0A`, `RIFF` with `WEBP` at bytes 8..12, or `is_heif`. `is_heif`: `ftyp` at bytes 4..8 and a brand at 8..12 that starts with `he` or equals `mif1` / `msf1`. Slice with `data.get(..)` so a short file cannot panic. The image check must run before the HTML check wherever sniffing happens (Task 3): `looks_like_html` scans the whole payload for `<pre`.

- [ ] **Step 4: Run the tests**

Run: `cargo test --lib receipt_service`
Expected: PASS, all tests; the three `live_ocr_*` tests reported as ignored.

- [ ] **Step 5: Run the live tests**

Run: `cargo test --lib ocr -- --ignored`
Expected: `4 passed`: the three tests above plus `live_ocr_photo_fixture_rotated_imports`.

`live_ocr_photo_fixture_rotated_imports` was added in the final review pass. It makes the same assertions as `live_ocr_photo_fixture_parses_and_imports` on `tests/fixtures/check_photo_rotated.jpg`: the rendered receipt turned 90° counter-clockwise, with a 36-byte EXIF segment (orientation 6) spliced in after the SOI, because ImageMagick cannot write the tag. It fails as soon as the engine stops passing the orientation to Vision.

- [ ] **Step 6: Commit**

```bash
git add src/common/services/receipt_service.rs
git commit -m "Sniff receipt photos and extract their text through a local OCR engine"
```

---

### Task 3: Route images through the engine in `import_bytes`

**Files:**
- Modify: `src/common/services/expense_service.rs` (`import_bytes`, `mod tests`)
- Modify: `src/common/services/receipt_service.rs` (`import_receipt_text` visibility)

**Interfaces:**
- Consumes: `receipt_service::looks_like_image`, `receipt_service::extract_image_text` (Task 2)
- Produces: `pub(crate) async fn receipt_service::import_receipt_text(state: &AppState, user_id: Uuid, text: &str) -> AppResult<ReceiptReport>`
- Produces: `import_bytes(state, user_id, data)` unchanged for callers. Internally it calls the private `import_bytes_with(state, user_id, data, ocr: impl Fn(&[u8]) -> AppResult<String>)`, the same seam as `convert_to_usd` → `convert(fetch_rate)` in `usd_conversion.rs`.

- [ ] **Step 1: Write the failing tests** in `mod tests` of `expense_service.rs`

```rust
const OCR_TEXT: &str = "1000001\nЯблоко РБ 1кг\n1.16 x 1.072 1.24\n\
2000002\nХлеб\n1.00 x1 1.00\n\
3000003\nМолоко\n2.00 x1 2.00\n\
4000004\nСыр\n7.27 x1 7.27\n\
ИТОГО К ОПЛАТЕ 11.51\n02-11-2026 18:34\nУИ: 0000000000000000000000B1\n";

#[tokio::test]
async fn test_import_bytes_image_routes_through_ocr() {
    for magic in [
        &b"\xFF\xD8\xFF\xE0"[..],
        &b"\x89PNG\r\n\x1A\n"[..],
        &b"RIFF\x00\x00\x00\x00WEBP"[..],
        &b"\x00\x00\x00\x18ftypheic"[..],
    ] {
        let (state, user_id) = registered_state().await;
        let image = [magic, b" payload"].concat();
        let expected = image.clone();
        let (outcome, _) = import_bytes_with(&state, user_id, &image, move |bytes| {
            assert_eq!(bytes, expected.as_slice());
            Ok(OCR_TEXT.to_string())
        })
        .await
        .unwrap();
        let UploadOutcome::Receipt(report) = outcome else {
            panic!("expected receipt outcome");
        };
        assert_eq!(report.status, ReceiptStatus::Pending);
        assert_eq!(report.item_count, 4);
        assert_eq!(report.total, dec!(11.51));
    }
}

#[tokio::test]
async fn test_import_bytes_image_ocr_error_writes_nothing() {
    let (state, user_id) = registered_state().await;
    let err = import_bytes_with(&state, user_id, b"\xFF\xD8\xFF\xE0 payload", |_| {
        Err(AppError::BadRequest(
            "detally-ocr failed (exit status: 3): no text recognized".into(),
        ))
    })
    .await
    .unwrap_err();
    assert!(
        matches!(err, AppError::BadRequest(ref msg) if msg.contains("no text recognized")),
        "{err:?}"
    );
    let receipts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM receipts")
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(receipts, 0);
}
```

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo test --lib expense_service::tests::test_import_bytes_image`
Expected: FAIL to compile — `cannot find function `import_bytes_with``.

- [ ] **Step 3: Implement**

`import_receipt_text` in `receipt_service.rs` becomes `pub(crate)`. In `expense_service.rs`, `import_bytes` keeps its signature and delegates to `import_bytes_with` with `super::receipt_service::extract_image_text`. In `import_bytes_with`, between the `%PDF-` branch and the HTML branch:

```rust
} else if super::receipt_service::looks_like_image(data) {
    let text = ocr(data)?;
    let report = super::receipt_service::import_receipt_text(state, user_id, &text).await?;
    UploadOutcome::Receipt(report)
} else if super::receipt_service::looks_like_html(data) {
```

- [ ] **Step 4: Run the tests**

Run: `cargo test --lib expense_service`
Expected: PASS, all tests.

- [ ] **Step 5: Commit**

```bash
git add src/common/services/expense_service.rs src/common/services/receipt_service.rs
git commit -m "Import receipt photos through the OCR engine"
```

---

### Task 4: CLI help and the live end-to-end tests

**Files:**
- Modify: `src/cli/views.rs` (`render_help`, `test_render_help_matches_legacy_layout`)
- Modify: `tests/cli_tests.rs`
- Modify: `tests/expenses_tests.rs`

**Interfaces:**
- Consumes: `import_bytes` (Task 3), `tests/fixtures/check_photo.png` (Task 1)

- [ ] **Step 1: Change the pinned help text in `test_render_help_matches_legacy_layout`**

Replace the `upload` row of `expected` with:

```
  upload <path|url>                                               import a Monefy CSV, Euroopt PDF/HTML receipt, receipt photo, or receipt URL
```

- [ ] **Step 2: Run it to verify it fails**

Run: `cargo test --lib views::tests::test_render_help_matches_legacy_layout`
Expected: FAIL — the rendered row ends with `receipt, or receipt URL`.

- [ ] **Step 3: Update the help row in `render_help`**

`("upload <path|url>", "import a Monefy CSV, Euroopt PDF/HTML receipt, receipt photo, or receipt URL")`

- [ ] **Step 4: Run the views tests**

Run: `cargo test --lib cli::views`
Expected: PASS.

- [ ] **Step 5: Add the live CLI test to `tests/cli_tests.rs`**

Next to `html_fixture_path`:

```rust
fn photo_fixture_path() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/check_photo.png")
        .to_str()
        .unwrap()
        .to_string()
}

#[test]
#[ignore = "needs the built detally-ocr engine (macOS)"]
fn live_ocr_cli_upload_photo_receipt() {
    let script = format!(
        "2\nuser@example.com\npassword123\nupload {}\nexit\n",
        photo_fixture_path()
    );
    let (stdout, _stderr, code) = run_cli(&["cli"], &script);
    assert_eq!(code, Some(0));
    assert!(stdout.contains(
        "No matching expense for receipt 2026-11-02, 11.51 BYN — saved as pending, will attach when the CSV row is imported"
    ));
}
```

- [ ] **Step 6: Add the live web test to `tests/expenses_tests.rs`** after `test_upload_html_receipt`

```rust
#[tokio::test]
#[ignore = "needs the built detally-ocr engine (macOS)"]
async fn live_ocr_web_upload_photo_receipt() {
    let (app, state) = common::create_test_app_with_state().await;
    let (token, _user_id) = common::register_and_login(&state).await;
    let image = include_bytes!("fixtures/check_photo.png");

    let body = upload_bytes(&app, &token, "check_photo.png", "image/png", image).await;

    assert_eq!(body["status"].as_str().unwrap(), "pending");
    assert_eq!(body["total"].as_str().unwrap(), "11.51");
    assert_eq!(body["item_count"].as_u64().unwrap(), 4);
}
```

- [ ] **Step 7: Run everything**

Run: `cargo test`
Expected: PASS; the `live_ocr_*` tests reported as ignored.

Run: `cargo test ocr -- --ignored`
Expected: `6 passed` (4 unit, 1 CLI, 1 web).

- [ ] **Step 8: Commit**

```bash
git add src/cli/views.rs tests/cli_tests.rs tests/expenses_tests.rs
git commit -m "Document photo uploads in the CLI help and cover the live photo flows"
```

---

### Task 5: README and CLAUDE.md

**Files:**
- Modify: `README.md`
- Modify: `CLAUDE.md`

- [ ] **Step 1: README**

- Endpoints table: `upload` and `receipts/url` take a receipt as "PDF, HTML, or photo".
- Receipts section: one paragraph on photos. JPEG, PNG, HEIC and WebP; the OCR engine is built once with `swiftc -O tools/detally-ocr/main.swift -o tools/detally-ocr/detally-ocr` (macOS with Xcode); it stays in the project folder and is run from there, nothing is installed system-wide; the contract (image on stdin, text lines on stdout) lets another OS drop in its own engine at the same path.
- Example usage: `curl -F "file=@receipt.jpg"`.
- CLI table: `upload <path|url>` — "Import a Monefy CSV or a receipt (PDF or HTML file, photo, or URL)".
- Project structure: `tools/detally-ocr/main.swift` and `tests/fixtures/check_photo.png`.
- Testing: the real counts from `cargo test`, and the `cargo test ocr -- --ignored` line.

- [ ] **Step 2: CLAUDE.md**

- Architecture, the `import_bytes` bullet: order is now `%PDF-`, image magic (JPEG, PNG, HEIC, WebP), HTML, else Monefy CSV. Photo text comes from the OCR engine in `tools/detally-ocr/`, run by its project path.
- Add the rule: project tooling stays inside the project folder. No system installs, nothing on `PATH` (`pdftotext` is the pre-existing exception).
- Testing: the default run stubs the engine (closure injected into `import_bytes_with`); the real engine runs only in `live_ocr_*` tests — `cargo test ocr -- --ignored`, macOS with the engine built. `check_photo_rotated.jpg` pins orientation handling.
- Fixtures: `check_photo.png` is the `check.pdf` text rendered with ImageMagick, and why the PDF itself must not be rendered.
- Gotchas: image sniff before the HTML check; Vision returns column fragments in arbitrary order and boxes for the upright image.

- [ ] **Step 3: Verify**

Run: `cargo clippy && cargo test && cargo test ocr -- --ignored`
Expected: no clippy warnings; `cargo test` green with the `live_ocr_*` tests ignored; the live run `6 passed`.

Run: `DATABASE_URL=sqlite:///tmp/detally_ocr_check.db cargo run -- cli`, then `upload tests/fixtures/check_photo.png`, `receipts`, the same upload again, `exit`
Expected: "No matching expense for receipt 2026-11-02, 11.51 BYN — saved as pending…", a table with 4 items, then "Receipt already uploaded: 2026-11-02, 11.51 BYN (still pending)". Remove `/tmp/detally_ocr_check.db` afterwards.

- [ ] **Step 4: Commit**

```bash
git add README.md CLAUDE.md
git commit -m "Document receipt photo import"
```

---

## Progress

All five tasks are done on `feature/48-receipt-photo-ocr`.

| Task | Commit  | Result                                                                                     |
| ---- | ------- | ------------------------------------------------------------------------------------------ |
| 1    | `5e7d251` | Engine built into `tools/detally-ocr/`, fixtures `check_photo.png` and `blank.png`           |
| 2    | `db72649` | `looks_like_image`, `run_text_extractor`, `extract_image_text`, live OCR tests               |
| 3    | `7f247e3` | Image branch in `import_bytes`, stubbed routing tests                                        |
| 4    | `ea034cc` | CLI help text, live CLI and web tests                                                        |
| 5    | `898d02f` | README, CLAUDE.md, design limits                                                             |

Final review by a fresh reviewer over the whole branch: no critical findings. One fix pass:

- Orientation handling now has a regression test: `tests/fixtures/check_photo_rotated.jpg` and `live_ocr_photo_fixture_rotated_imports`. The plan's claim that no fixture could be committed was wrong: a rotated image with a spliced-in EXIF tag works.
- The engine contract states that an engine reads stdin to the end before writing more than a pipe buffer.
- This plan no longer quotes lines from a real receipt.

Final state: `cargo clippy` clean; `cargo test` green without the engine (195 unit, 57 integration); `cargo test ocr -- --ignored` 6 passed.

Measured by the review, left for the next stages: Vision returns `×` (U+00D7) for the price multiplier at some image widths and `MULTIPLIERS` does not know it (stage 2); stdin is still written on the caller's thread, so the contract rule above is what keeps a chatty engine from deadlocking (stage 3, or a writer thread).
