# Plan: CLI usability pass, and what comes after it

Issue: #64. Branch: `feature/64-cli-usability-pass`.
The design is in this file, as in the plans of #54 to #62. There is no separate spec.

## Context

- The request: propose a project improvement, think about how convenient the CLI is, and give recommendations.
- Checked by reading `src/cli/*` and by running the built debug binary on `sqlite::memory:` with the public fixtures. No issue and no PR was open.
- What is already good and stays as it is: completion and hints, the period words, one line per file during a folder upload, messages in plain words.

## Recommendations

Ranked by how often it gets in the way, against what it costs.

| # | Improvement | What is wrong today | Size |
|---|---|---|---|
| 1 | **CLI usability pass** (this plan) | papercuts in every session: web words in errors, `stats` without a period | small, no decision |
| 2 | `list`: the expenses in the CLI | there are totals and receipt items, a single transaction cannot be seen | medium |
| 3 | Fewer answers to sign in | `1`, email, password before the first command, at every launch | a decision, then medium |
| 4 | Pending receipts: why, forget, retry | `receipts` lists them, nothing can be done with one | medium |
| 5 | Project: Dependabot, the debug server, photos in the web UI | 7 alerts open, a public secret on `0.0.0.0` | small to medium |

2 to 5 are described under "After the pass". Each is a separate issue.

## Approaches

1. **The small pass first, then one issue per feature — chosen.** The pass removes what gets in the way at every launch. It needs no decision beyond taste. `list`, sign-in and pending receipts each need a design of their own.
2. **`list` first.** It is the largest gap, but it is a new command with a grammar and a table, and the papercuts stay.
3. **One issue for the pass and the features.** One review would cover things of different weight, and a rejected feature would hold back the fixes.

## Behavior of the pass

Every item is independent. Two are marked taste: strike them if you disagree.

### 1. Errors in plain words (`views.rs`, `session.rs`, `commands.rs`)

```text
Error: bad request: unknown stats option 'foo'    ->  Error: unknown stats option 'foo'
Error: validation error: invalid email            ->  Error: invalid email
Error: unauthorized                (wrong password) ->  Error: wrong email or password
Error: conflict: email already registered         ->  Error: email already registered
notes.txt  not imported: bad request: expected at least 8 columns, got 1
                                                  ->  notes.txt  not imported: expected at least 8 columns, got 1
```

- `views::error_text` drops the prefix of `BadRequest`, `Validation` and `Conflict`, and names the sign-in failure. The other variants keep theirs: `internal error:` and `database error:` say that the input is not at fault.
- `session::write_error` and `views::folder_failure_line` use it.
- `usage: upload <path|url>` is stale: `<path|url|folder>`.

### 2. `stats` says what it shows (`commands.rs`, `views.rs`)

The first line names the period, as `items` does. A caption, when there is one, follows on the next line.

```text
detally> stats account last month
Expenses 2026-11-01 - 2026-11-30

Account               Income       Expense
Payment card      281.06 USD    181.91 USD

detally> stats
Expenses for all dates
(1 expense excluded, no USD amount)

Total income        281.06 USD
```

The empty answers name the period too: `No expenses found for the selected period.` becomes `No expenses 2026-11-01 - 2026-11-30.` or `No expenses for all dates.`. The same for `No receipts …`. Both use `views::range_label`.

### 3. Startup (`main.rs`, `cli.rs`)

- `detally --help`, `-h` and `help` print the usage and exit 0. `--version` and `-V` print `detally 0.1.0`. Today all of them answer `Unknown argument`.

  ```text
  Usage: detally [cli]

    (no argument)  start the web server
    cli            start the interactive CLI
  ```

- Without `DATABASE_URL` the CLI panics today. New: one line and exit code 1.
  `Error: DATABASE_URL is not set. Copy .env.sample to .env and point DATABASE_URL to a database outside the repository.`
  An empty value counts as unset.
- A database that cannot be opened, and a session that fails, end the same way: `Error: …` and exit code 1. Before, they exited with 0.

### 4. One size limit (`commands.rs`)

A single file goes through `import_file`, so it gets the folder's limit of 64 MiB. Today only a folder has it.

### 5. Completion knows what is typed (`line_io.rs`)

Tab after `stats timeline` offers `summary`, which then fails with `duplicate stats view`.

- A word already on the line is not offered again: the view, `native`, the period, `top`.
- After `last` and after `timeline`: only `day week month year`.
- After `from`, `to`, `top` and `find`: nothing, a value comes next.
- The unit after `timeline` is a grouping, so a period still follows: `stats timeline week month`.
- A period and `from`/`to` are not offered together. The command refuses that pair.
- A multi-byte space (`U+00A0`, which a pasted command can carry) no longer makes Tab panic.

### 6. Bars (`views.rs`) — taste

```text
Category                  Amount    Share
Food                  113.82 USD   56.98%  ███████████
Gifts                  27.67 USD   13.85%  ███

Period                           Income       Expense
2026-04                      180.81 USD    136.01 USD  ████████████████████
2026-05                      100.25 USD     63.74 USD  █████████
```

- `stats category`: by Share. `stats timeline`: by Expense against the largest.
- 20 cells at most. A row above zero always gets one cell.
- `items top` keeps its Share without a bar: the product names need the width.

### 7. Help (`views.rs`) — taste

Today: 13 rows of up to 166 characters, `Euroopt` (the parser is store-neutral), and the periods only in a footnote. New: every line at most 100 characters, the grammar on five lines, and examples. The README table stays the full reference.

```text
Commands:
  upload <path|url|folder>   import a Monefy CSV or a receipt (PDF, HTML, photo, URL), or a folder
  stats [VIEW] [PERIOD]      overview: totals and spending by category
  items [PERIOD]             receipt items by day and receipt (BYN)
  items top [N]              top products by amount spent (default 10)
  items find <text>          receipt lines whose name contains the text (the rest of the line)
  receipts                   pending receipts, waiting for a matching expense
  unconverted                expenses still missing a USD amount
  help                       show this help
  exit                       quit

VIEW     summary, category, account, timeline [day|week|month|year]
PERIOD   day, week, month, year, with 'last' in front for the previous one ('last month'),
         or one date, or 'from <date> to <date>'
native   stats shows USD by default; 'native' gives the original currencies, USD when mixed.
Dates are YYYY-MM-DD. A period cannot be combined with 'from' or 'to'.

Examples:
  stats last month     stats account native     stats timeline week
  items top 5          items find молоко        upload ~/receipts
```

## Changes

- `src/main.rs`: the usage and the version.
- `src/cli.rs`: the `DATABASE_URL` message.
- `src/cli/views.rs`: `error_text`; `range_label` becomes `pub(crate)`; `bar`; `render_help`; `render_categories` and `render_timeline` take the bar; `folder_failure_line`.
- `src/cli/session.rs`: `write_error`.
- `src/cli/commands.rs`: the Upload arm (`import_file`), the Stats and Items arms (the header, the empty answers), the `usage` message.
- `src/cli/line_io.rs`: `complete_line`.
- `tests/cli_tests.rs`, `README.md`, `CLAUDE.md` (one line under CLI Mode for `error_text`).

Reused: `views::range_label`, `import_file` in `commands.rs`, `STATS_WORDS` and `ITEMS_WORDS` in `line_io.rs`, `style::red`.

## Steps

To resume, continue at the first unchecked box. Each step is test first, then the code, then a commit that ticks the box.

- [x] 0. Create the issue, the branch, and commit this plan.
- [x] 1. `views::error_text` and its tests. The two callers. The 16 assertions on the old prefixes follow, and the `usage` message.
- [x] 2. The `stats` header and the period in the empty answers of `stats` and `items`.
- [x] 3. Startup. The test for a missing `DATABASE_URL` sets the variable to an empty string instead of running from an empty temporary folder: an empty value counts as unset, and `.env` never overrides a variable that is set, so it cannot feed a database path into that debug binary.
- [x] 4. One size limit, with a sparse file of 65 MiB.
- [x] 5. The completion rules, as unit tests on `complete_line`.
- [x] 6. Bars (taste).
- [x] 7. Help (taste), with a test on the whole output.
- [x] 8. `README.md`: the `stats` and folder samples, one sentence for the size limit. `CLAUDE.md`.
- [x] 9. A manual run on a throwaway database, then `cargo clippy` and `cargo test`. Move the plan to `docs/plans/completed/`, push, open the PR.

## After the review

The whole-branch review of 2026-12-30 found nothing critical and two important gaps. Both are fixed, each with a test that was red first:

- A `DATABASE_URL` that is set but cannot be opened, and a session that fails, ended with exit code 0, while a missing `DATABASE_URL` ends with 1. Both now print `Error: …` and exit with 1 (`cli::fail`).
- The tests of `--help` and `--version` started the binary without `DATABASE_URL`, so a change in `main` could have made it read `.env`. They now set it to an empty string, as the test of the missing variable does.

Fixed as well, because step 5 reworks that function: Tab after a multi-byte space panicked in `complete_line`.

Calls made along the way:

- An empty `DATABASE_URL` counts as unset (step 3). A test for the missing variable sets an empty string, because unset it would read `.env`.
- A period and `from`/`to` are not offered together (step 5), one rule more than planned.
- The help has five grammar lines, not three, so that each line stays within 100 characters (step 7). A command verb stays bold in a color terminal.
- `CLAUDE.md` has one clause more than planned: the empty string in a test for a missing `DATABASE_URL`.

Left as they are, for the owner to decide:

- `detally cli --help` opens the session: only the first argument is read. An unknown first argument is refused.
- The bar rounds half to even: 7.5 % and 12.5 % both get 2 cells. The share printed next to it is rounded the same way.
- The hint says `DATABASE_URL is not set` also when the value is empty.
- Three new tests of the bar do not take the style lock, like 13 older ones. A colored test running at the same moment could make them fail. That has not been seen in a run.
- `README.md` does not mention `--help` and `--version`.
- The header says `Expenses` on the views that also show income (`stats account`, `stats summary`), as in the sample above.
- `items top` and `items find` answer `No items …` without the period. The plan names only `No expenses` and `No receipts`.
- The commands are case-sensitive (`Stats` is unknown), and completion follows.
- `stats from timeline` + Tab still offers the units. The command is wrong at that point anyway.

## After the pass: separate issues

### `list`: the expenses in the CLI

The CLI shows totals (`stats`) and receipt items (`items`), never a transaction. That blocks the receipt workflow too: a receipt stays pending, and there is no way to see what was recorded that day.

```text
detally> list 2026-11-02
Expenses 2026-11-02

2026-11-02  Payment card  Food       11.51 BYN   3.27 USD  Euroopt  receipt
2026-11-02  Cash          Eating out  8.00 BYN   2.27 USD  Lunch

2 expenses, 19.51 BYN, 5.54 USD
```

- Grammar: `list [PERIOD] [from <date>] [to <date>] [find <text>] [category <text>] [cash|card]`. It reuses `DateRange`, `split_find` and the filters of `expense_service`.
- The last 50 at most, newest first, with a line that says how to narrow.
- `receipt` marks an expense that has one. A same-day BYN expense without it is what a pending receipt can attach to.

### Fewer answers to sign in

Three answers before the first command, at every launch. The web API needs the password. Locally the database file can be read anyway, so the prompt guards little beyond itself.

1. Remember the last email. The `Email:` prompt gets a default. One small file. It saves typing, not a prompt.
2. Stay signed in on this machine (my pick). After a password login the CLI writes a token into a `0600` file and signs it with a random secret kept in the database: one table, one migration, zero new dependencies. `logout` forgets it. It also unlocks what #62 rejected only for the lack of a sign-in: `detally cli upload ~/receipts`, `detally cli stats month`.
3. No password when the database has one user. The least code, but it changes the auth that the README describes.

### Pending receipts: why, forget, retry

- `receipts` lists four columns and no hint. It could say why each one waits: the same-day BYN expenses without a receipt, and the difference.
- A pending receipt cannot be removed, in the CLI or in the web UI. A wrong photo stays forever. `receipts forget <n>`.
- Only a CSV import tries the pending receipts again. An expense edited in the web UI (`update_expense`) does not.

### Project

- **Dependabot.** 7 alerts, checked on 2026-12-29. `rsa` 0.9.10 comes with `sqlx-mysql`. `rustls` 0.23.40 (4 alerts) and `openssl` 0.10.79 come with the TLS backends of `reqwest`. `jsonwebtoken` 9.3.1 is a direct dependency. `cargo update --dry-run` shows what a lock-only update closes. It was not run.
- **The debug server.** It signs tokens with a public secret, prints one that lives 10 years, and binds `0.0.0.0`. On a shared network anyone can read the data. In a debug build, bind `127.0.0.1` unless an environment variable says otherwise.
- **The web UI** cannot upload a photo, the most common receipt.

## Out of scope

- Everything under "After the pass".
- A path as the terminal pastes it. Quotes and backslash escapes stay as they are: not done, the owner's call on 2026-12-29.
- History across sessions. `rustyline` has `load_history` and `append_history`; where the file lives is the owner's call.
- The valid words in an option error.
- The server: `Config::from_env` still panics on a missing `JWT_SECRET` or `DATABASE_URL`.
- A pager, and another default period for `stats`.

## Verification

- `cargo clippy` is clean and `cargo test` passes offline. The CLI tests start the real binary with `DATABASE_URL` set to a temporary database.
- A manual run on a throwaway database, never the real one: `DATABASE_URL=sqlite:/tmp/detally_usability.db cargo run -- cli`. Every sample above is checked line by line, with a folder of public fixtures.
- Tab is checked in a real terminal. The rules are unit-tested, because the editor needs a TTY. It was driven through a pseudo-terminal, not by hand.
