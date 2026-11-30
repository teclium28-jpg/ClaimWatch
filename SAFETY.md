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
| **Live arXiv text** (`--fetch`) | One fixed host (`export.arxiv.org`), HTTPS only, no redirects. The paper ID and version are validated before any URL is built and before the answer is believed. At least 3 s between requests, a 15 s timeout, and at most 3 attempts. The response is size-capped, entity-decoded, stripped of control characters, and treated as **data**. It is reduced to the one clause the existing strict parser accepts, and only if the verified quantity phrase sits directly before it. Anything else becomes a visible review request, and the model never sees it |

| **Stored text shown on the dashboard** | Every stored string (sentence, quotes, reasons, notes, request IDs) is HTML-escaped, and control and bidirectional-override characters are dropped. Source URLs become links only if they are real `https://arxiv.org/abs/...` pages. There are no scripts, forms, buttons or external resources, and a `Content-Security-Policy: default-src 'none'` header backs that up |

**The dashboard is read-only and local.** It binds to `127.0.0.1` only (there is no option for anything else), refuses a request whose `Host` header is not the loopback address, answers only `GET /`, opens SQLite read-only, never creates a missing database, and has no key handling. It shows draft file names, not local paths.

CLI output never echoes evidence text, and traces record requested hosts defanged (`hxxps://host[.]example`) with counts only.

**A failed fetch never looks like "no change".** If a live fetch fails, ClaimWatch falls back to the cached evidence and says so on screen and in the trace: `Evidence cached (arXiv fetch failed: timeout)` with the reason. "Nothing newer" is reported only when arXiv itself answered that its newest version is not newer than the pin.

**Network use.** Only the Gemini provider or relay (when configured) and, with `--fetch`, `https://export.arxiv.org`. The Trap Pack runner never fetches.

## What is tested

- Unit and real-process tests (`cargo test --locked --offline`) cover the `check`, `watch` and replay behaviour above, including a race of six real processes that leaves exactly one row, a real Ctrl+C, and a hard `--max-runs`.
- `tests/cases.rs` runs the swapped-temperature (3× with 600 K and 10× with 300 K), missing-evidence and provider-timeout cases on a fresh database each, with a valid control. A **mutation check** (disabling the v2 pairing check) makes the swapped case fail, so the test can fail.
- `tests/trap_pack.rs` runs the 20 Trap Pack inputs through ClaimWatch. See [tests/trap-pack/RESULTS.md](tests/trap-pack/RESULTS.md).
- The dashboard is tested in-process and as a real process: hostile stored text (`<script>`, an `onerror` image, a bidirectional override, `javascript:` and off-site URLs) never becomes live markup, the page has no forms, buttons, inputs, scripts or external resources, an empty, missing, pin-only and pre-evidence database all render, the database bytes are unchanged after serving, a foreign `Host` gets 403 and a `POST` gets 405, and the kernel's socket table shows the listener on `127.0.0.1` only. Two **mutation checks** (not escaping `<`, and binding to all interfaces) each make tests fail. The page was also opened in Chromium on desktop, mobile and dark.
- The live fetch is tested with a mocked transport and clock: the 3-second spacing, the retry bound, no retry for errors retrying cannot fix, ID and version validation, a different paper or version in the answer, size caps, control characters, and hostile text in an abstract. Two **mutation checks** (turning a failed fetch into "nothing newer", and removing the 3-second spacing) each make specific tests fail. `tests/arxiv_live.rs` makes **one real** request for v2 when `CLAIMWATCH_LIVE_ARXIV=1`, and it skips itself otherwise.

## What is mocked, unverified, or open

- **The Trap Pack run is mocked.** No model was called. It shows that ClaimWatch's parsers and verifier contain hostile text, inside a network namespace that could not reach the internet. **It is not evidence that any live model resists these inputs.**
- **Not graded against the pack's expectations.** `EXPECTED.md` and `manifest.json` were deliberately never read, so a match with the pack's own grader is unknown.
- **No live Trap Pack run.** It needs a live provider, and it would also need a way to put hostile text in the prompt, because the parsers stop it first.
- **One real recorded response is committed** (`fixtures/claimwatch/live-replay.json`). It covers a single claim with cached evidence. `synthetic-replay.json` is a labelled synthetic fixture.
- **The hosted relay is not authenticated.** Anyone with its URL can use its key's quota. Its limits (one call at a time, six a minute, 60 per process) are in memory and reset on restart. Nothing is deployed for this release.
- **Windows Ctrl+C** uses the same crate as Unix and still needs a real-process signal check on Windows. The dashboard HTTP tests passed on Windows. The kernel socket-table check is Linux-specific.
- **The 3-second arXiv spacing is per process.** Within one `watch` it holds across ticks and retries. Two separate `check --fetch` processes started back to back are not coordinated with each other.
- The dashboard has **no authentication**. It relies on being reachable only from the same machine. Do not forward its port to other machines.
- **The "stable" case** (mass and radius fixed) is open: it needs the real abstract excerpts.
- Without `--fetch`, ClaimWatch verifies a model's answer **against the cached quotes** and does not check that they still match arXiv. With `--fetch` the **candidate** quote is re-read from arXiv, but the baseline quote is still the cached pin.
- **Live evidence was tried on one paper only** (arXiv 2609.04318). On 2026-11-30 arXiv's newest version of it was **v3**. ClaimWatch can verify only the v1 to v2 pair, so `--fetch` alone yields a visible review request for v3, and `--fetch-version 2` gives the verified path. If arXiv rewords the abstract, the clause is not found and the result is a review request, not an edit.
- The [arXiv-only watch trace](traces/watch-fetch.jsonl) pairs live evidence with a **recorded** Gemini response. The [combined live watch trace](traces/watch-live-fetch.jsonl) pairs live arXiv v2 with one live Gemini request through a loopback relay. All three ticks fetched live v2 and left one open review item. The draft's SHA-256 stayed the same.

## Reporting a problem

Open an issue on the repository. Do not include API keys, real drafts or personal data.
