# Plan: import every file of a folder from the CLI

Issue: #62. Branch: `feature/62-cli-folder-import`.
The design is in this file, as in the plans of #54 to #60. There is no separate spec.

## Context

- `upload <path|url>` imports one file. Given a folder, it answers `cannot read '<path>': Is a directory (os error 21)`.
- The request: in the CLI, give a folder path and import everything importable in it automatically. Files in subfolders are left alone.
- Every importable kind already goes through `expense_service::import_bytes` (PDF, photo, HTML, else Monefy CSV), so the batch only lists the folder and calls it once per file.
- The OCR engine takes 0.7 to 2.1 seconds per photo on this machine. A folder of 30 photos runs for about a minute, so the result of each file is printed as soon as it is done.

## Behavior

`upload <folder>` inside the CLI session, after login. No new command word.

1. **What is imported.** Every regular file that lies directly in the folder. Three things are left out:
   - dot-files (`.DS_Store`);
   - subfolders: they are never read, and the first line says how many there are;
   - files larger than 64 MiB: no receipt or export is that big, and a file is read whole, so a multi-gigabyte file can kill the session. Such a file is listed like a failed one.
2. **Order.** By file name, `.csv` files last. The receipts are pending before the CSV is imported, and a CSV import matches pending receipts exact first, then within 1 BYN (`attach_pending_receipts`).
3. **Errors.** A file that cannot be imported (unreadable, not a receipt, not a Monefy CSV) is listed with its reason, and the batch goes on. Any other error stops the batch: a missing OCR engine or `pdftotext`, a database error. Every file is its own import, so what was imported before stays imported.
4. **The folder is never changed.** Nothing is moved, renamed or deleted. There is no confirmation prompt: a second run reports duplicates, as a second `upload` does today.
5. **`~` works.** `upload ~/receipts` opens the folder under the home directory. Tab completion offers `~/…` paths, and `upload` could not open one until now, for a file either.

### Output

```text
detally> upload receipts
Importing 4 files from receipts (2 subfolders skipped)
check.pdf               receipt 2026-11-02, 11.51 BYN, 4 items, pending
check3.html             receipt already uploaded: 2026-09-15, 13.76 BYN (still pending)
notes.txt               not imported: bad request: expected at least 8 columns, got 1
monefy.csv              41 expenses imported, 1 pending receipt attached

4 files: 1 receipt imported, 41 expenses imported, 1 duplicate, 1 file not imported
Converted 41 expenses to USD
```

- One line per file. The file name stands in a column at least 24 characters wide. The words are the ones `upload` uses today (`attached to matching expense`, `pending`, `receipt already uploaded`, `duplicates`). Parts that are zero are left out.
- The summary is bold, like the footer of `items`.
- The last line is `Converted N expenses to USD`, with `, N left unconverted (will retry on next upload)` when a BYN expense has no rate. `converted` is summed over the files. `skipped` is taken from the last import, because `convert_to_usd` counts the same unconverted expense again on every call.
- An empty folder: `No files to import in '<path>'.`
- A missing folder: `Error: bad request: cannot read '<path>': …`, the message of a missing file.
- A stopped batch: the lines so far, `Stopped at '<name>' (file 4 of 12).`, then the usual `Error: …`.

## Rejected

- A new command word (`import <folder>`): the path already says what it is.
- Stopping at the first failed file: one bad photo would block the rest.
- Going by file extension: `import_bytes` goes by content, so a receipt without an extension imports too. A file that is nothing of the kind is listed.
- Printing everything at the end: a minute of silence on a folder of photos.
- A one-shot `detally import <folder>` outside the session: it needs a way to sign in without prompts. "CLI mode" is the interactive session, as in the README.
- Handing the whole `LineIo` to `commands::execute` instead of a callback: it is wider, and a test would have to parse the output of a `PlainLineIo` to see one line.

## Changes

- `src/cli/commands.rs`
  - `folder_files(dir)` reads the folder with `std::fs::read_dir`: regular files only (`is_file`, so a symlink to a file is a file), no dot-files, subfolders counted, sorted by name with `.csv` in any case last.
  - `expand_home(path, home)`: a path that is `~` or starts with `~/` is read from the home directory (`std::env::home_dir()`). It goes for files and folders. The output keeps the path as it was typed.
  - `execute` gets a fourth parameter, `progress: &mut dyn FnMut(&str) -> AppResult<()>`, and still returns `Outcome`. The `Command::Upload` arm returns early for a directory: the first line and one line per file go through `progress`, the summary comes back as `Outcome::Output`. No other command uses `progress`.
  - The loop calls `std::fs::read` and `expense_service::import_bytes` per file. A read error and an `AppError::BadRequest` are that file's line. Any other error stops the batch.
  - The 28 calls of `execute` in the tests get `&mut |_| Ok(())`.
- `src/cli/session.rs`: the loop passes `&mut |text| write_line(io, text)` to `execute`. The `match` on the result stays.
- `src/cli/views.rs`: `FolderReport` with the counts, `folder_file_line`, `render_folder_header`, `render_folder_summary`. The `upload` line of `render_help` says that a folder works.
- `tests/cli_tests.rs`: five offline tests (every file in order, a subfolder and a dot-file skipped; CSV last, attaching the receipts before it; a missing folder; an empty folder; `~` for a folder and for a file) and one ignored live test with a photo.
- `README.md`: the `upload` row of "CLI Mode" and the sample above. `CLAUDE.md`: one line under Architecture and one under CLI Mode.
- `docs/plans/2026-12-27-cli-folder-import.md`: this plan, the first commit of the branch.

## Steps

To resume, continue at the first unchecked box. Each step is test first, then the code, then a commit that ticks the box.

- [x] 0. Create the issue, the branch, and commit this plan.
- [x] 1. `views.rs`: `folder_file_line`, `render_folder_header`, `render_folder_summary` and their tests (singular and plural, zero parts left out, the unconverted tail).
- [x] 2. `commands.rs`: `folder_files` and its tests (order, `.CSV` last, dot-files, subfolders, a missing folder). `expand_home` and its tests (`~`, `~/x`, `~user/x` left alone).
- [x] 3. `commands.rs`: the `progress` parameter, the folder arm, the stop rule. Tests with a temporary folder built from `tests/fixtures`: every file in order, CSV last and attaching the receipts before it, a failed file and the batch going on, dot-files and subfolders skipped, an oversized file (a sparse file), an empty folder, a second run with duplicates, and a stop on a closed pool (a bad file is listed, the next file stops, the last is never reached).
- [x] 4. `session.rs`: pass the writer as `progress`. A script test checks that the lines come out in order, in one reply.
- [x] 5. The help text and its test, `README.md`, `CLAUDE.md`.
- [x] 6. `tests/cli_tests.rs`: the same cases through the real binary, plus `live_ocr_cli_upload_folder_photo` (`#[ignore]`, needs the engine).
- [x] 7. A manual run on a throwaway database: `DATABASE_URL=sqlite:/tmp/<name>.db cargo run -- cli`, with a temporary folder of public fixtures (PDF, HTML, a photo), a junk file and a subfolder.
- [x] 8. `cargo clippy`, `cargo test`, `cargo test ocr -- --ignored`.
- [x] 9. Move the plan to `docs/plans/completed/`, push, open the PR.

## After the review

The whole-branch review found nothing critical or important. One bug was found by a test before it: `upload ~/receipts` answered `cannot read '~/receipts'`, because the folder was found by the expanded path and read by the typed one. `import_folder(dir, shown)` reads `dir` and names `shown`, the path as typed, in every line, an unreadable file's included. The test for `~` was red before the fix.

Left as they are, for the owner to decide:

- A CSV with a header and no rows shows `0 expenses imported` on its line. When it is the only file, the summary says `nothing imported`.
- Receipts that a CSV attaches while it imports no new expense (`0 expenses imported, 41 duplicates, 1 pending receipt attached`) are on that line only. The summary counts the file as a duplicate.
- An entry that is neither a file nor a folder (a broken symlink, a socket, a FIFO) is neither read nor listed. Reading a FIFO can block the session, so only `is_file` entries are opened.
- The unreadable-file test needs a user that is not root.

## Verification

- `cargo clippy` is clean, apart from what `main` already shows.
- `cargo test` passes offline and needs no OCR engine: no offline test puts an image in the folder.
- `cargo test ocr -- --ignored` passes with the engine built, the new test included.
- The manual run prints the lines of the sample, in that order, and leaves the folder unchanged.
- The temp database of the manual run is deleted afterwards; the debug build never sees the real one.

## Out of scope

- The web UI and the API.
- Moving, renaming or deleting files after the import, or a "processed" subfolder.
- Quotes in a path: `upload "/my folder"` keeps the quotes, as for a file today.
- A glob (`upload *.jpg`).
- A size limit for a single `upload`: the 64 MiB limit is for folders only.
