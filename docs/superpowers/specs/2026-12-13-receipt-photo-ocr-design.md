# Receipt photo import — design

Issue: teremo4ek/detally#48 · Branch: `feature/48-receipt-photo-ocr`

## Intent

Receipts often arrive as phone photos (HEIC, JPEG). `upload` accepts a Monefy CSV and receipts as PDF or HTML only, so those receipts are typed in by hand or lost. A photo should end up exactly where a PDF does: line items attached to the matching expense, or stored as pending until the CSV row arrives.

Production runs on Linux, so the OCR engine has to be replaceable without touching the import pipeline. The macOS Vision engine is the first implementation and the test bed.

## Goals

- `upload <photo>` in the CLI imports JPEG, PNG, HEIC and WebP receipts through the existing parser, matching, pending and dedup logic.
- Swapping the engine on Linux means replacing one executable. No Rust change.
- `cargo test` stays offline and green on a machine without the engine.
- Everything lives inside the project folder: no system install, nothing looked up on `PATH`.

## Non-goals

- Changes to the web UI.
- Parser support for receipt formats that only appear on photos (stage 2).
- An engine for Linux (stage 3).
- New Rust dependencies.

## Anti-goal

- A photo leaves the machine, or anything is installed system-wide to process it.
- Tests that need the network or the engine to pass.

## Constraints

- Every import goes through `expense_service::import_bytes`, which sniffs content in a fixed order.
- The parser works on whole lines, top to bottom. Whatever produces the text has to deliver that.
- Photos with personal data (cashier names, fiscal ids) stay out of the public repository.

## Approaches

**A. macOS Vision behind a neutral engine contract — chosen.** A small Swift program in `tools/detally-ocr/` reads the image on stdin and prints text lines on stdout. Rust only knows the contract. Free, offline, photos stay on the machine, reads HEIC with EXIF rotation, and held up on real photos: both sample receipts came out with almost no errors.

Rejected variants of the delivery:

- Binary installed to `/usr/local/bin` and found on `PATH`, like `pdftotext`. Rejected by the owner: project tooling stays inside the project folder, nothing goes into the system.
- Vision called from Rust through `objc2` crates. New heavy dependencies and macOS-only code inside the crate.

**B. Tesseract.** Cross-platform and available from apt, but clearly worse on real photos without preprocessing (perspective, faded thermal paper) and it cannot read HEIC. It remains a candidate for the Linux slot.

**C. Cloud OCR or a vision model API.** The most robust on bad photos, but photos leave the machine, and it needs a key, network and per-call cost. Tests cannot run offline against it.

## Decisions

1. **Engine contract.** Executable at `tools/detally-ocr/detally-ocr`. Image bytes on stdin, recognized text lines on stdout (top to bottom, columns of one printed line joined by a space). Failure is a non-zero exit with a message on stderr: `2` cannot decode, `3` no text recognized, `4` recognition failed. The engine reads stdin to the end before it writes more than a pipe buffer to stdout or stderr: the caller sends the whole image first and drains the pipes only after the engine exits.
2. **Location.** The path is baked at build time from `CARGO_MANIFEST_DIR`, the way `include_bytes!` finds fixtures. The built binary is not committed.
3. **Vision request.** Accurate level, language correction off (it rewrites product names, codes and the fiscal id), languages `ru-RU` and `en-US`, no minimum text height (small print on a long receipt is below the default cut-off). The image's EXIF orientation is passed to Vision, so boxes come back for the upright image. `tests/fixtures/check_photo_rotated.jpg` pins this.
4. **Line assembly.** Vision returns column fragments in arbitrary order. The engine sorts them by vertical center and joins fragments whose centers are closer than half the smaller height, left to right.
5. **Sniffing order** in `import_bytes`: `%PDF-` → image magic → HTML → CSV. The image check runs before the HTML check because `looks_like_html` scans the whole payload for `<pre`, which arbitrary image bytes could match.
6. **Test strategy.** The default run stubs the engine (a closure injected into the import). The real engine runs only in `#[ignore]`d `live_ocr_*` tests: `cargo test ocr -- --ignored`.
7. **Web.** The UI is untouched. `/api/expenses/upload` accepts photos because the pipeline is shared.

## Known limits

- OCR takes 1–3 s per photo and runs synchronously, like `pdftotext`.
- Photos are a CLI feature for now. Through the web endpoint, a photo above the default 2 MB request limit is rejected as a 400 multipart error, not a 413, and the web UI has no photo handling. To be addressed with web support.
- Only JPEG, PNG, HEIC and WebP are sniffed. Any other binary still falls through to the CSV branch and its "CSV file must be UTF-8" error.
- The engine path is baked at build time. A binary moved away from the folder it was built in cannot find the engine and fails photo uploads with `Internal` naming that path. Rebuild in place, or add an override when deployment needs one.
- At this stage only a clean image of a Euroopt receipt imports end to end. The text of the real samples is recognized correctly, but the parser does not know their receipt format yet (stage 2).
- Vision confuses look-alike characters in the fiscal id (`0/O/D`, `1/B`, `8/B`). The id is the dedup key, so re-uploading the same photo can create a second receipt.

## Left for later

- **Stage 2, recognition on real photos.** The first sample is a third receipt format: item code, price, quantity and total on one line, names wrapped over two lines, card payment printed as `БАНК.КАРТА`, separator dashes read as `-`. The parser needs rules for these, and a dedup that survives a misread fiscal id.
- **Stage 3, Linux engine.** An executable with the same contract at the same path: Tesseract, or a wrapper around PaddleOCR.
