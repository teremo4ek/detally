# CLI item reports (`items`) and period words — design

## Intent

The CLI can only show aggregates of expenses (`stats`). Receipt line items are stored (`receipt_items`) but cannot be listed, so there is no way to see what was bought in a day, a week, or a month, or to look up one product. This change adds a receipt-item report to the CLI and quick period words to both reporting commands. It is CLI-only: the web UI already shows the items of a single receipt.

## Goals

- See the items of a day, week, or month without typing dates.
- Look up one product across receipts.
- Get the same quick periods on `stats`.

## Non-goals

- No schema, web API, or web UI changes; `receipts` (the pending list) stays as it is.
- No USD for items: receipts are BYN and pending receipts have no USD. Compare with `stats native`.
- No fuzzy product matching or product dictionary. `top` merges by exact name, case-insensitively, because one product prints differently in each store chain.
- No item-to-category filter, no pager, no listing of individual expenses.

## Anti-goals

- A report that silently skips pending receipts. A receipt uploaded today stays pending until the next CSV import, so `items day` would be empty on the day of purchase.
- Changing the order or the content of the existing pending-receipts output.

## Constraints

- Receipts carry a date but no time: within a day they appear in insertion order.
- Amounts are TEXT `Decimal`. Aggregates are computed in Rust, never with `SUM()` in SQL.
- Zero new dependencies, errors go through `AppError`, CLI strings in English.

## Approaches

1. **New top-level verb `items` — chosen.** Items differ from `stats` in source (receipts, not expenses), currency (BYN, no `native`), and options (`top`, `find`), so they get their own grammar and `stats` stays about expenses.
2. **A `stats items` view.** One reporting verb, but `week` would mean a period in `stats week` and a grouping in `stats timeline week`, and the USD default and `native` do not fit items.
3. **Extending `receipts` to `receipts week`.** No new word, but bare `receipts` would mean "pending only" while `receipts week` means every receipt, and it gives no product ranking.

## Grammar

```text
items  [PERIOD] [top [N]] [find <text>] [from <date>] [to <date>]
stats  [summary|category|account|timeline [unit]] [native] [PERIOD] [from <date>] [to <date>]
PERIOD := day|week|month|year [last]  |  YYYY-MM-DD
```

- Tokens are order-independent, except `find <text>`: `find` takes the rest of the line and comes last.
- A period cannot be combined with `from` or `to`. No period and no dates means everything.
- `stats timeline <unit>` is still a grouping. As a consequence, `stats timeline last week` is valid: a monthly timeline of last week.

## Periods

| Period | Current | With `last` |
|---|---|---|
| day | today | yesterday |
| week | Monday to Sunday of today | previous Monday to Sunday |
| month | first to last day of the month | previous calendar month |
| year | January 1 to December 31 | previous year |

A bare `YYYY-MM-DD` is one day. "Today" is the local date. Weeks start on Monday, as in `stats timeline week`.

## Modes and output

Amounts are always BYN, and every price is printed with the code as in `stats`. `{range}` is the resolved period: `2026-12-14 - 2026-12-20`, a single date when both ends are equal, `from 2026-12-01`, `until 2026-12-14`, or `for all dates`.

**Journal** (`items [PERIOD]`): every receipt, attached and pending, by day then receipt.

```text
Receipts 2026-12-14

2026-12-14  2 receipts  5.62 BYN
      4.23 BYN  Payment card  Euroopt  Food
        1.16 BYN x 1.072      1.24 BYN  Яблоко РБ 1кг
        2.99 BYN x 1          2.99 BYN  Риет-салат "САМОЕ ВРЕМЯ"(ветч/сыр)140г
      1.39 BYN  Cash          pending
        1.39 BYN x 1          1.39 BYN  ХЛЕБЦЫ ПОЛОЦКИЕ РЖАН.ЭКСТРУЗИОННЫЕ.80Г

2 receipts, 3 items, 5.62 BYN (1 pending, 1.39 BYN)
```

**Ranking** (`items [PERIOD] top [N]`, default 10): lines merged by case-insensitive name, sorted by amount then name. "Bought" counts distinct receipts; the share is rounded to one decimal.

```text
Top products matching "молоко" 2026-12-01 - 2026-12-31

  Qty  Bought    Amount BYN  Share   Product
    4       2     11.96 BYN   14.2%  МОЛОКО ПИТ.УЛЬТРАПАСТ.ЯСЬ БЕЛОУС 3.2% 1Л

Top 10 of 87 products, 38.20 of 84.10 BYN
```

When every product is shown the last line is `8 products, 31.13 BYN`.

**Search** (`items [PERIOD] find <text>`): a case-insensitive substring match on the name, the same rule as the web description search.

```text
Items matching "молоко" 2026-12-01 - 2026-12-31

2026-12-03      2.98 BYN x 1          2.98 BYN  МОЛОКО ПИТ.УЛЬТРАПАСТ.ЯСЬ БЕЛОУС 3.2% 1Л
2026-12-05      0.82 BYN x 1          0.82 BYN  МОЛОКО ДЕТ.ДЕПИ 3.2% 250МЛ

2 lines, 3.80 BYN
```

Empty states: `No receipts found for the selected period.` and `No items matching "{text}".`

## Errors

All are `AppError::BadRequest`:

| Input | Message |
|---|---|
| `items last`, `stats last` | `'last' requires a period: day, week, month or year` |
| `items week from 2026-01-01` | `a period cannot be combined with 'from' or 'to'` |
| `items week week`, `items 2026-12-10 week` | `duplicate period '{token}'` |
| `items last last`, `items top top` | `duplicate 'last'`, `duplicate 'top'` |
| `items top 0` | `'top' requires a positive number` |
| `items native`, `items top abc` | `unknown items option '{token}'` |
| `items find` | `'find' requires text` |
| `items 5`, `items 2026-13-01` | `invalid date '{token}', expected format YYYY-MM-DD` |

## Left to the builder

- The names and shapes of the item aggregations and the exact column widths inside the layouts above.
- How the local date reaches the parser; the reference plan passes it into `parse_command`, so `Command` and `execute` stay clock-free and tests use a fixed date.
- How the receipts query shares its code with the pending list; the pending list keeps its insertion order.
