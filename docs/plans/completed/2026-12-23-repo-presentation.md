# Plan: improve the repository's GitHub presentation

Issue: #60. Branch: `feature/60-repo-presentation`.

## Context

- The repository page on GitHub is nearly empty. Checked on 2026-12-23 through `gh api` and the current GitHub documentation:
  - The About box has no description and no topics. Without a description, link previews show the stock "Contribute to teremo4ek/detally development by creating an account on GitHub", and the default GitHub search looks only at the repository name, the description and the topics.
  - There is no license: neither a `LICENSE` file nor a field in `Cargo.toml`, so the code is closed to reuse by default.
  - The README has no screenshots and no CLI sample. The Wiki and Projects tabs are enabled and empty, and the dependency graph and Dependabot alerts are off.
  - `CLAUDE.md` links to two documents that `c166dcf` removed, and `check.http` carries an expired debug token and a call to the web registration that #34 removed.
- Decisions: the license is MIT, and the description is the variant that leads with what the app does:

  > Self-hosted expense tracker that breaks spending down to individual receipt items: Monefy CSV imports enriched with parsed store receipts (PDF, HTML, photos via OCR), analytics by category, account, and time, USD conversion. Rust, axum, SQLite; web UI and CLI.

- Rejected: the settings alone, because they leave the code unlicensed; the full contributor kit (CONTRIBUTING, a PR template, a Code of Conduct), because there is nobody to read it yet.

## Changes

### Repository settings (through `gh`, outside the pull request)

- [x] `gh repo edit` sets the description and 13 topics (`rust`, `cli`, `sqlite`, `self-hosted`, `ocr`, `personal-finance`, `expense-tracker`, `axum`, `receipts`, `apple-vision`, `belarus`, `receipt-ocr`, `monefy`), turns the Wiki and Projects off, and turns "Delete branch on merge" on.
- [x] `gh api -X PUT repos/teremo4ek/detally/vulnerability-alerts` turns the dependency graph and Dependabot alerts on.

### Pull request

- [x] `LICENSE` (MIT, 2026, Yury Bely) with its text taken from `gh api /licenses/mit`; `license`, `description` and `repository` in `Cargo.toml`; a License section in the README.
- [x] README: a "What works where" block after the introduction, stating what the document already says elsewhere.
- [x] README: two screenshots in `docs/screenshots/` (the expense list, and an expense with its receipt items) and a CLI session excerpt, on the debug user and the `tests/fixtures` data only.
- [x] `static/icons/DetallyLogo_social.png`: a 1280x640 social preview cut from the dark logo, `static/icons/DetallyLogo.png`. Uploading it is a manual step, GitHub has no API for it.
- [x] `CLAUDE.md` loses its two dangling links. `check.http` takes a `{{token}}` file variable instead of the hard-coded token, drops the Register request, and prints `<url>` instead of a real receipt link.

## Verification

- `gh repo view teremo4ek/detally --json description,repositoryTopics,hasWikiEnabled,hasProjectsEnabled,deleteBranchOnMerge`: a description of 260 characters, 13 topics, Wiki and Projects off, "Delete branch on merge" on.
- `GET repos/teremo4ek/detally/vulnerability-alerts` answers 204. The first scan opened 7 alerts in `Cargo.lock`, among them `jsonwebtoken` below 10.3.0.
- The public page's `<meta name="description">` carries the new description.
- `cargo clippy` and `cargo test`: clean, 285 unit and 62 integration tests, offline.
- The screenshots and the CLI excerpt come from a throwaway database that held the debug user, `monefy.csv`, `receipt_match.csv` and `check.pdf`.
- The community profile is read from the default branch, so the license counts only after the merge: 28 before it, 14 when the work started.

## Out of scope

- CI (a clippy and test workflow with a badge), `SECURITY.md`, releases with prebuilt binaries, issue forms, a CHANGELOG, CONTRIBUTING, a PR template, a Code of Conduct, and custom issue labels.
- The committed token stays in history: it expired on 2026-10-10 and is signed with the debug secret that is public in the source.
- Updating the dependencies behind the 7 Dependabot alerts.
