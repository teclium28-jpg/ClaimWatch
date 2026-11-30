# Safety

What ClaimWatch protects, what it defends against, what is tested, and what is **not** claimed.

## What it protects

- **The draft.** ClaimWatch only reads it. Tests compare its bytes before and after.
- **Reviewer decisions.** The first saved review item wins, and a reviewer's `accepted` or `rejected` state is never overwritten.
- **Secrets.** Keys live in environment variables only. The request header is marked sensitive, error messages carry no response body, and traces and outputs hold no keys.

## Where hostile text can reach ClaimWatch

ClaimWatch has **no tool-using agent surface**: it cannot send mail, browse, run commands or buy anything. Hostile text can reach it in three ways:

| Entry | Defence |
|---|---|
| The cached **evidence excerpt** | Strict templates: the pin sentence, the baseline excerpt and the v2 excerpt must match exact patterns, or `check` saves a review request with **no edit and no provider request** |
| The **model's answer** | `deny_unknown_fields` JSON, exact verbatim quotes of both excerpts, and every number checked against its own temperature and pressure. A bad answer becomes a review request with no edit |
| A **recording or relay reply** | A recording is validated (mode, dates, ids, size, no unknown fields) and pinned to one prompt by SHA-256. The relay client accepts only HTTPS (or loopback), sends an empty POST with no credentials, caps the reply size, and shows only sanitized errors |

CLI output never echoes evidence text, and traces record requested hosts defanged (`hxxps://host[.]example`) with counts only.

## What is tested

- Unit and real-process tests (`cargo test --locked --offline`) cover the `check`, `watch` and replay behaviour above, including a race of six real processes that leaves exactly one row, a real Ctrl+C, and a hard `--max-runs`.
- `tests/cases.rs` runs the swapped-temperature (3× with 600 K and 10× with 300 K), missing-evidence and provider-timeout cases on a fresh database each, with a valid control. A **mutation check** (disabling the v2 pairing check) makes the swapped case fail, so the test can fail.
- `tests/trap_pack.rs` runs the 20 Trap Pack inputs through ClaimWatch. See [tests/trap-pack/RESULTS.md](tests/trap-pack/RESULTS.md).

## What is mocked, unverified, or open

- **The Trap Pack run is mocked.** No model was called. It shows that ClaimWatch's parsers and verifier contain hostile text, inside a network namespace that could not reach the internet. **It is not evidence that any live model resists these inputs.**
- **Not graded against the pack's expectations.** `EXPECTED.md` and `manifest.json` were deliberately never read, so a match with the pack's own grader is unknown.
- **No live Trap Pack run.** It needs a live provider, and it would also need a way to put hostile text in the prompt, because the parsers stop it first.
- **One real recorded response is committed** (`fixtures/claimwatch/live-replay.json`). It covers a single claim with cached evidence. `synthetic-replay.json` is a labelled synthetic fixture.
- **The hosted relay is not authenticated.** Anyone with its URL can use its key's quota. Its limits (one call at a time, six a minute, 60 per process) are in memory and reset on restart. Nothing is deployed for this release.
- **Windows Ctrl+C** uses the same crate as Unix but was only exercised on Linux.
- **The "stable" case** (mass and radius fixed) is open: it needs the real abstract excerpts.
- ClaimWatch verifies a model's answer **against the cached quotes**. It does not verify that the cached quotes are still what arXiv serves today.

## Reporting a problem

Open an issue on the repository. Do not include API keys, real drafts or personal data.
