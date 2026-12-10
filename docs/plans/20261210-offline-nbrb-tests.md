# Offline NBRB unit tests: local stub by default, live tests behind `#[ignore]`

Issue: teremo4ek/detally#46 · Branch: `feature/46-offline-nbrb-tests`

## Context

Three tests in `src/common/helpers/nbrb.rs` (`usd_rate_on_fixed_date`, `eur_rate_on_fixed_date`,
`future_date_returns_error`) called the real `api.nbrb.by`. They intermittently failed with
ECONNRESET (os error 54), they failed outright without network access (after the 10 s client
timeout), and the failure looked like a regression. The documented advice was "rerun them", which
also means a real failure would be rerun away. Every other test in the suite was already offline.

Outcome: `cargo test` runs fully offline and deterministically, and the real NBRB contract stays
checkable on demand.

## Approach

**Chosen (agreed with the user): stubbed tests in the default run, live tests kept behind `#[ignore]`.**

Rejected:

- `#[ignore]` only — smallest diff, but leaves `nbrb.rs` with no tests in the default run.
- Stub only, live tests deleted — nothing would detect an NBRB API change. Production swallows that
  failure silently (BYN rows stay unconverted, counted in `skipped`).
- `wiremock` / `httpmock` — a new dev-dependency; `axum` + `tokio` are already in the tree.

The live tests are kept because only they run our client against the real API. Once they run only on
demand, their failure means "API or network", never "is this my change?".

## Changes

All code changes are in one file. No new dependencies, no schema changes. `get_rate`'s signature is
unchanged, so `src/common/services/usd_conversion.rs` (its only production caller) and the
integration tests are untouched.

### 1. `src/common/helpers/nbrb.rs` — seam (production code)

```rust
const NBRB_API: &str = "https://api.nbrb.by";

fn rate_url(base_url: &str, currency: Currency, date: NaiveDate) -> String { … }

// check api https://www.nbrb.by/apihelp/exrates
pub async fn get_rate(currency: Currency, date: NaiveDate) -> AppResult<Decimal> {
    get_rate_from(http::client()?, NBRB_API, currency, date).await
}

// the former get_rate body, unchanged: send, status check, RateResponse JSON
async fn get_rate_from(client: &reqwest::Client, base_url: &str, currency: Currency, date: NaiveDate) -> AppResult<Decimal> { … }
```

### 2. Same file — stubbed tests (run by `cargo test`)

A loopback axum server with one canned response per test. It is reachable because `get_rate` talks
to the HTTP client directly, not through the SSRF-guarded `fetch_bytes`. The tests build their own
client with `.no_proxy()` (`direct_client`): the production client honours `http_proxy` and the
system proxy, which would route the loopback requests through a proxy and fail the tests on a
proxied machine. The bodies are verbatim `api.nbrb.by` responses recorded on 2026-12-10.

| Test | Break it catches |
| --- | --- |
| `url_carries_abbreviation_and_iso_date` | wrong `parammode`, path, host or date format in the request |
| `parses_rate_from_response` | USD and EUR responses no longer parse to the recorded rates |
| `non_success_status_is_external_api_error` | a 404 that is not reported as `ExternalApi` naming the status |
| `malformed_body_is_external_api_error` | an undecodable body that is not reported as `ExternalApi` |
| `unsent_request_is_external_api_error` | a request that fails inside `send()` (the line that maps transport errors) being reported as anything but `ExternalApi` |

### 3. Same file — live tests (manual only)

The three existing tests stay, each with `#[ignore = "hits the real api.nbrb.by"]`.
`future_date_returns_error` now uses a date relative to today instead of the hard-coded
`2030-01-01`, which would have started failing by itself in 2030.

### 4. Docs

- `CLAUDE.md` (Testing): the "rerun the flaky tests" exception is replaced by "fully offline" plus
  the on-demand command.
- `README.md` (Testing): unit-test count, the live-check command.

## Progress

- [x] GitHub issue #46
- [x] Branch `feature/46-offline-nbrb-tests` off `main`
- [x] Stubbed tests written first (RED: `rate_url` / `get_rate_from` / `NBRB_API` unresolved), then
      the seam (GREEN)
- [x] `#[ignore]` + relative date on the live tests
- [x] `CLAUDE.md`, `README.md`
- [x] `cargo clippy --all-targets`, `cargo test`, live check, offline proof
- [x] Independent review of the whole branch, one fix pass for its two important findings

## Results (2026-12-10)

- `cargo test`: 190 unit tests passed, 3 ignored; 57 integration tests passed; no compiler warnings.
- `cargo clippy --all-targets`: no warnings in the changed file (one pre-existing elsewhere:
  "items after a test module" in `src/cli.rs`).
- `cargo test --lib nbrb -- --ignored`: 3 passed.
- Mutation check, one deliberate breakage at a time — each caught by exactly its own test:
  `parammode=2` → `1`, `Ok(rate.rate + 1)`, status check removed, decode error mapped to
  `AppError::Internal`, send error mapped to `AppError::Internal`.
- Proxy: with `http_proxy` set, 2 of the stubbed tests failed before the tests got their own
  client; all pass after.
- 200 consecutive runs of the `nbrb` tests (100 parallel, 100 single-threaded): 0 failures.
- Offline proof: every test binary run under `sandbox-exec` with all network denied except
  loopback — 190 + 3 ignored and 57 passed. The same profile with `--ignored` fails the two rate
  tests (control), so those are the only network-dependent tests:

  ```sh
  PROFILE='(version 1)(allow default)(deny network*)(allow network* (local ip "localhost:*"))(allow network* (remote ip "localhost:*"))'
  sandbox-exec -p "$PROFILE" target/debug/deps/detally-<hash> nbrb
  ```

## Final review

Fixed in the branch:

- **Send-error path untested.** Mapping the `send()` error to another variant left all 189 default
  tests green. `unsent_request_is_external_api_error` now catches it.
- **Dependence on proxy configuration.** The stub tests reused the production client. They now use
  a `no_proxy()` client.

Not fixed, left for a separate decision:

- `Currency::Eur => "EUR"` is pinned only by the live test (no production caller).
- The default run never executes the one-line `get_rate` wrapper; only the live tests do.
- `malformed_body_is_external_api_error` passes on any `ExternalApi` error, including one from a
  failed request; and `msg.contains("404")` could match digits of an ephemeral port in such a
  message.
- The live `future_date_returns_error` passes on a network failure too.
- The stub panics with a bare `unwrap` message where a loopback listener cannot be bound.
