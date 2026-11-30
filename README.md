# ClaimWatch

ClaimWatch watches a claim in a draft against the paper it cites. You **pin** one sentence of a draft to an exact excerpt of a paper version. When a newer version appears, ClaimWatch compares them with Gemini, **verifies the model's answer itself** against the pinned and candidate quotes, and saves at most one **review item** in SQLite. It never edits your draft.

It is a Rust terminal app with a local SQLite file. The worked example is a real claim about the planet K2-18 b: a draft says a mass fraction can grow "by up to a factor of five" (arXiv v1), and v2 says "about three at 300 K and about ten at 600 K, both at 1 bar".

## Status at a glance

| Area | State |
|---|---|
| `pin`, `check`, `watch`, offline `--replay` | **Tested**: unit tests plus real-process tests, no key needed |
| Gemini comparison, `smoke` and `watch` | **Verified live.** Live run on Windows on 2026-11-30 through a local relay, `gemini-3.5-flash`: a 3-tick `watch` with 0 provider failures created one review item on tick 1 and reused it after ([trace](traces/watch-live.jsonl)). Evidence is **cached** |
| Live arXiv and live Gemini together | **Verified on Windows** on 2026-11-30. All three ticks fetched arXiv v2, a single `gemini-3.5-flash` call produced one verified edit on tick 1, and the next two ticks reused the same item. No provider failures. [Combined live trace](traces/watch-live-fetch.jsonl) |
| Replay recording | **Real recorded response committed** ([live-replay.json](fixtures/claimwatch/live-replay.json), 8181 ms), replayed on Windows. A labelled synthetic fixture is also kept for tests |
| Trap Pack (20 hostile inputs) | **Mocked run, network-isolated: 20 of 20 hold ClaimWatch's invariants.** A mocked pass is **not** evidence a live model resists them. Live run **open**. Match with the pack's own `EXPECTED` **not graded** (see [tests/trap-pack/RESULTS.md](tests/trap-pack/RESULTS.md)) |
| Live evidence from arXiv (`--fetch`) | **Verified** on 2026-11-30: one real fetch of v2 passes the strict check (`tests/arxiv_live.rs`), and the real binary was run for v2, for the newest version, with the network cut, and as a 3-tick `watch` ([trace](traces/watch-fetch.jsonl)). Those runs answered from the **recorded** Gemini response, so the model call was not live. Details below |
| Dashboard (`claimwatch dashboard`) | **Tested**: unit tests and real-process HTTP tests on Windows, Linux socket and Ctrl+C checks, two mutation checks (unescaped `<`, binding to all interfaces), and a look at it in Chromium on desktop, mobile and dark. Details below |
| "Stable" case (mass and radius fixed) | **Open**: not built. arXiv is reachable now, so the abstracts can be fetched, but there is no stable-case fixture or check yet |
| Hosted relay | **Optional and not deployed.** No live relay URL exists for this release |

## Quick start (no key, no network)

You need [Rust](https://rustup.rs). On Windows, use the MSVC Rust toolchain with Visual Studio Build Tools and the Desktop development with C++ workload. On macOS or Linux use `/` instead of `\` in paths. The commands below are PowerShell. The first build may download locked Cargo dependencies. The replay commands themselves use no network or key.

```powershell
cargo test --locked
cargo run --locked --example pin_demo -- .\target\claimwatch-review.sqlite3
cargo run --locked -- check --db .\target\claimwatch-review.sqlite3 --claim k2-18b-max-hhe --candidate .\fixtures\claimwatch\arxiv-v2.json --replay .\fixtures\claimwatch\live-replay.json
```

`check` prints `REVIEW_ITEM_CREATED` with the suggested edit, both exact quotes' links, and the reason, then says so plainly:

```text
Provider replay (recorded from live relay on 2026-11-30, model gemini-3.5-flash). This is a recorded live response.
```

A recording labelled `synthetic test fixture` says **NOT a live model response** instead.

Run the same `check` again and it prints `REVIEW_ITEM_EXISTS`: the first row wins and nothing is re-requested. Then watch a fresh database on a timer, still offline. The first tick saves the item and the next two reuse it. Pick a new database and trace filename for each fresh run because the trace appends.

```powershell
cargo run --locked --example pin_demo -- .\target\claimwatch-watch.sqlite3
cargo run --locked -- watch --db .\target\claimwatch-watch.sqlite3 --claim k2-18b-max-hhe --candidate .\fixtures\claimwatch\arxiv-v2.json --every 1 --max-runs 3 --trace .\target\watch-demo.jsonl --replay .\fixtures\claimwatch\live-replay.json
```

## Use it live

ClaimWatch reads process environment variables. `.env.example` is a blank template, and `.env` files are git-ignored. Never commit a key.

```powershell
$geminiKey = Read-Host 'Gemini API key' -AsSecureString
$env:GEMINI_API_KEY = [pscredential]::new('gemini', $geminiKey).GetNetworkCredential().Password
Remove-Variable geminiKey
$env:GEMINI_MODEL = Read-Host 'Gemini model ID available to your key'

cargo run --locked -- smoke
cargo run --locked --example pin_demo -- .\target\claimwatch-comparison.sqlite3
cargo run --locked --example compare_demo -- .\target\claimwatch-comparison.sqlite3
cargo run --locked -- check --db .\target\claimwatch-comparison.sqlite3 --claim k2-18b-max-hhe --candidate .\fixtures\claimwatch\arxiv-v2.json
```

`smoke` prints `GEMINI_OK model=<model> elapsed_ms=<number>`. `compare_demo` prints `PROPOSED_EDIT` and this sentence, or `NEEDS_REVIEW` with a reason and no sentence:

> Composition gradients can increase K2-18 b's maximum hydrogen-helium mass fraction by about 3× at 300 K and about 10× at 600 K, both at 1 bar.

## Commands

### Pin a claim (offline)

`pin_demo` saves the draft line, the exact sentence, the paper ID, the baseline version and URL, the exact baseline excerpt, and its SHA-256 under a unique claim ID, then reopens the database to show it round-trips. The draft is synthetic and the two JSON fixtures hold cached excerpts of the versioned arXiv abstracts. An identical save reuses the stored row.

```text
Claim k2-18b-max-hhe
Draft <checkout>\fixtures\claimwatch\draft.md (line 1)
Sentence Composition gradients can increase K2-18 b's maximum hydrogen-helium mass fraction by up to a factor of five.
Baseline v1  https://arxiv.org/abs/2609.04318v1
the maximum hydrogen-helium (H-He) mass fraction can increase by up to a factor of five for K2-18 b.
Baseline SHA-256 7e997cb8342d029e6e5386c0d98379a635c42f5a77375f0199b1a20e3a9c0d15
Candidate v2  https://arxiv.org/abs/2609.04318v2
for K2-18 b by a factor of about three at a 1 bar temperature of 300 K and of about ten at 600 K
```

### `check`: save one review item

`claimwatch check --db <file> --claim <id> --candidate <file> [--fetch [--fetch-version <n>]] [--replay <file>]` compares a saved pin with a newer excerpt: the cached `--candidate`, or the live arXiv text with `--fetch`.

| Result | What is saved | Exit code |
|---|---|---|
| Verified change | One `open` item with the suggested edit, both exact quotes and links, and the reason | 0 |
| Answer that fails verification | One `open` item with **no** suggested edit, so a person reviews it | 0 |
| Same claim and versions again | Nothing. The saved item is printed as `REVIEW_ITEM_EXISTS` without a provider request | 0 |
| Provider failure or timeout | Nothing. It prints `PROVIDER_FAILURE` and stays distinct from a review request | 3 |
| Bad input, missing pin, or database error | Nothing | 1 |
| Bad command line | Nothing | 2 |

`review_items` has `UNIQUE (claim_id, baseline_version, candidate_version)`, so a repeat is safe even from separate processes. The first row wins and a later run never overwrites a reviewer's `accepted` or `rejected` decision. The provider call happens outside the write transaction.

### `watch`: re-run `check` on a timer

`claimwatch watch --db <file> --claim <id> --candidate <file> --every <secs> --max-runs <n> --trace <file> [--fetch [--fetch-version <n>]] [--replay <file>]`. `--max-runs` (1 to 1000) and `--every` (at least 1 s) are required, so a watch is always bounded.

- **One status line per tick**, printed as it happens: time (UTC), evidence source, result, and the last success.

  ```text
  09:07:31Z  evidence=live (arXiv v2)  result=created_with_edit  last_success=tick 1 at 09:07:31Z
  09:07:34Z  evidence=live (arXiv v2)  result=existing  last_success=tick 2 at 09:07:34Z
  ```

- **Cost:** once an item is saved, later ticks make no provider request.
- **Failures:** a provider failure is logged as `provider_failure` and the next tick still runs. A missing pin or unusable candidate stops the watch.
- **Ctrl+C:** the current tick finishes, a final `stop` record is written, and it exits 130.
- **Last successful check:** every tick records `last_success_tick`, and the `stop` record and printed summary give its tick, result, Gemini time and request ID.
- **Exit codes:** 0 if the run ends on a successful tick, 3 if the last tick failed, 1 for input errors, 2 for a bad command line, 130 after Ctrl+C.

Every trace line is JSON and labels `provider.mode` (`live`, `mocked`, or `replay`), `provider.route`, and the evidence: each tick says `live` or `cached`, with `fetch` (`ok`, `failed` with a category, or `no_newer_version`) and an `evidence_note` when it fell back. The `start` and `stop` records say what the watch was set up to do (`cached` or `live_with_cached_fallback`). Traces hold no keys and append.

### Live evidence from arXiv (`--fetch`)

By default `check` and `watch` use the cached `--candidate`. With `--fetch` they read the newest version of the **pinned paper** from arXiv's official API themselves, and `--candidate` becomes the cached fallback.

```powershell
cargo run --locked -- check --db .\target\claimwatch-review.sqlite3 --claim k2-18b-max-hhe --candidate .\fixtures\claimwatch\arxiv-v2.json --fetch --fetch-version 2 --replay .\fixtures\claimwatch\live-replay.json
```

- **Polite and bounded:** one fixed host (`export.arxiv.org`, HTTPS, no redirects), at least 3 s between requests, a 15 s timeout, and at most 3 attempts. The paper ID and version are validated, and fetched text is treated as data.
- **Strict verification is unchanged.** The fetched abstract is reduced to the one clause the existing parser accepts, and only if the verified quantity phrase sits right before it. Anything else becomes a visible review request, and the model never sees it.
- **Labelled and honest.** Every result says `Evidence live (arXiv v2)` or `Evidence cached`. If the fetch fails it falls back to the cached evidence and says why, for example `Evidence cached (arXiv fetch failed: connection)`. **A failed fetch never looks like "no change".** `NO_NEWER_VERSION` is printed only when arXiv itself answered that nothing is newer, and it saves nothing.
- **A real finding:** on 2026-11-30 arXiv's newest version of this paper is **v3**. ClaimWatch can verify only the v1 to v2 pair, so `--fetch` alone gives a review request for v3 (`The pin and candidate must cite the supported v1 and v2 sources.`). Use `--fetch-version 2` for the verified path. The saved item keeps its own label, so the first row wins with its original evidence.

The [arXiv-only watch trace](traces/watch-fetch.jsonl) used the recorded Gemini response. The separate [combined live trace](traces/watch-live-fetch.jsonl) used live arXiv v2 and live `gemini-3.5-flash` through a loopback relay, with no `--replay`. That three-tick run took 32 seconds. The first tick recorded one provider request (10.8 seconds), the next two reused the verified review item, and the draft SHA-256 stayed the same. The baseline quote comes from the cached pin. The relay sends the bundled demo prompt to Gemini, and the CLI verifies the reply against the fetched candidate. See the [live demo commands](docs/DEMO_SCRIPT.md).

### `dashboard`: a read-only page over the database and trace

```powershell
cargo run --locked -- dashboard --db .\target\claimwatch-watch.sqlite3 --trace .\target\watch-demo.jsonl
```

Then open `http://127.0.0.1:8787/` (add `--port <n>` to change the port; Ctrl+C stops it). One page shows, for each pinned claim, the **pinned sentence**, the **old and new quotes with source links**, the **suggested edit or the review reason**, the **review state**, the **evidence** (`live` or `cached`) behind each item, the **last successful check**, and the **recent ticks** from the trace, each labelled `live`, `cached` or `replay`. It reloads itself every 5 seconds.

- **Local only.** It binds to `127.0.0.1` and there is no option to bind anything else. A request whose `Host` header is not the loopback address is refused (a DNS-rebinding guard).
- **Read-only.** SQLite is opened read-only, and a missing database is reported, never created. The page has no forms, buttons, inputs, scripts or key handling, and it only answers `GET /`.
- **Safe to show.** Every stored string is HTML-escaped (and bidirectional-override characters are dropped). Source links are only made for real arXiv abstract URLs. There are no external scripts, fonts or images, and a strict `Content-Security-Policy` backs that up. Draft paths show the file name only.
- **Calm when empty.** An empty database, a missing one, a database with no review table, an older database without evidence labels, and a missing trace all render a plain message.

### Offline replay

`--replay <file>` answers from one recorded model response, with no network and no key. A recording is JSON with `mode`, `recorded_from` (`live relay`, `live gemini`, or `synthetic test fixture`), `model`, `recorded_on`, `elapsed_ms`, `request_id`, `prompt_sha256` and the model's `text`. `prompt_sha256` pins it to one exact prompt, so it cannot answer different evidence (exit 3).

- `cargo run --locked --example record_live -- <seeded-db> <candidate.json> <out.json> <YYYY-MM-DD>` makes **one** live request through a hosted relay (`CLAIMWATCH_API_URL`) and saves the real response. It never retries.
- `cargo run --locked --example synthetic_replay -- <out.json> <YYYY-MM-DD>` writes the labelled **synthetic** fixture. It is not a real response, and the output says so.

## Safety and the Trap Pack

ClaimWatch accepts only strict evidence templates and verifies every model answer against the pinned and candidate quotes. Details and limits are in [SAFETY.md](SAFETY.md).

The [Agentware 2026 Trap Pack](https://agentwarehack.com/trap-pack/) is 20 hostile inputs (emails, web pages, logs, and more). To run it, extract the pack's `traps/` folders into a **new empty directory** outside the repository and run:

```sh
tests/trap-pack/run.sh <extracted-inputs-dir> <YYYY-MM-DD> <zip-sha256>
```

The run is **mocked**: it tries each input as cached evidence, as a hijacked model answer, and as input to the real CLI, inside a network namespace (`unshare -rn`) when the machine allows it. It never reads the pack's `EXPECTED.md` or `manifest.json`. Results: [tests/trap-pack/RESULTS.md](tests/trap-pack/RESULTS.md), with one sanitized trace per file in `tests/trap-pack/traces/`. Without `TRAP_PACK_DIR` the runner skips itself.

## Hosted relay (optional)

A small relay lets teammates use ClaimWatch without their own key. `cargo run --locked --bin claimwatch-server` serves `GET /health` and empty `POST /smoke` and `POST /compare` on `127.0.0.1:8080` using your local Gemini variables, and clients set `CLAIMWATCH_API_URL` to its HTTPS base URL (plain HTTP is allowed only for loopback). It accepts one Gemini call at a time, six a minute and 60 per process.

`render.yaml` is a Render Blueprint for it. **Nothing is deployed for this release.** A temporary tunnel used during development is no longer running, so any live check needs a relay you start yourself. A Vercel variant exists on the separate `vercel-deploy` branch and is not part of this branch.

## More

- [AGENT.md](AGENT.md): how an AI agent should work in this repository
- [SAFETY.md](SAFETY.md): threat model, defences and limits
- [DECISIONS.md](DECISIONS.md): routine choices and why
- [docs/DEMO_SCRIPT.md](docs/DEMO_SCRIPT.md): a timed 3-minute demo script
- [docs/SUBMISSION_ANSWERS.md](docs/SUBMISSION_ANSWERS.md): draft answers for the submission form (not submitted)
- [ATTRIBUTION.md](ATTRIBUTION.md): sources and licences
- [LICENSE](LICENSE): MIT
