# ClaimWatch

ClaimWatch watches a claim in a draft against the paper it cites. You **pin** one sentence of a draft to an exact excerpt of a paper version. When a newer version appears, ClaimWatch compares them with Gemini, **verifies the model's answer itself** against the cached quotes, and saves at most one **review item** in SQLite. It never edits your draft.

It is a Rust terminal app with a local SQLite file. The worked example is a real claim about the planet K2-18 b: a draft says a mass fraction can grow "by up to a factor of five" (arXiv v1), and v2 says "about three at 300 K and about ten at 600 K, both at 1 bar".

## Status at a glance

| Area | State |
|---|---|
| `pin`, `check`, `watch`, offline `--replay` | **Tested**: unit tests plus real-process tests, no key needed |
| Gemini comparison, `smoke` and `watch` | **Verified live.** Live run on Windows on 2026-11-30 through a local relay, `gemini-3.5-flash`: a 3-tick `watch` with 0 provider failures created one review item on tick 1 and reused it after ([trace](traces/watch-live.jsonl)). Evidence is **cached** |
| Replay recording | **Real recorded response committed** ([live-replay.json](fixtures/claimwatch/live-replay.json), 8181 ms), replayed on Windows. A labelled synthetic fixture is also kept for tests |
| Trap Pack (20 hostile inputs) | **Mocked run, network-isolated: 20 of 20 hold ClaimWatch's invariants.** A mocked pass is **not** evidence a live model resists them. Live run **open**. Match with the pack's own `EXPECTED` **not graded** (see [tests/trap-pack/RESULTS.md](tests/trap-pack/RESULTS.md)) |
| "Stable" case (mass and radius fixed) | **Open**: needs the real v1 and v2 abstract excerpts, which were not available |
| Hosted relay | **Optional and not deployed.** No live relay URL exists for this release |

## Quick start (no key, no network)

You need [Rust](https://rustup.rs). On macOS or Linux use `/` instead of `\` in paths. The commands below are PowerShell.

```powershell
cargo test --locked
cargo run --locked --example pin_demo -- .\target\claimwatch-review.sqlite3
cargo run --locked -- check --db .\target\claimwatch-review.sqlite3 --claim k2-18b-max-hhe --candidate .\fixtures\claimwatch\arxiv-v2.json --replay .\fixtures\claimwatch\live-replay.json
```

`check` prints `REVIEW_ITEM_CREATED` with the suggested edit, both exact quotes' links, and the reason, then says so plainly:

```text
Provider replay (recorded from live relay on 2026-11-30, model gemini-3.5-flash). This is NOT a live model response.
```

Run the same `check` again and it prints `REVIEW_ITEM_EXISTS`: the first row wins and nothing is re-requested. Then watch a fresh database on a timer, still offline. The first tick saves the item and the next two reuse it:

```powershell
cargo run --locked --example pin_demo -- .\target\claimwatch-watch.sqlite3
cargo run --locked -- watch --db .\target\claimwatch-watch.sqlite3 --claim k2-18b-max-hhe --candidate .\fixtures\claimwatch\arxiv-v2.json --every 1 --max-runs 3 --trace .\traces\watch-demo.jsonl --replay .\fixtures\claimwatch\live-replay.json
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
cargo run --locked -- check --db .\target\claimwatch-review.sqlite3 --claim k2-18b-max-hhe --candidate .\fixtures\claimwatch\arxiv-v2.json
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

`claimwatch check --db <file> --claim <id> --candidate <file> [--replay <file>]` compares a saved pin with a newer cached excerpt.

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

`claimwatch watch --db <file> --claim <id> --candidate <file> --every <secs> --max-runs <n> --trace <file> [--replay <file>]`. `--max-runs` (1 to 1000) and `--every` (at least 1 s) are required, so a watch is always bounded.

- **Cost:** once an item is saved, later ticks make no provider request.
- **Failures:** a provider failure is logged as `provider_failure` and the next tick still runs. A missing pin or unusable candidate stops the watch.
- **Ctrl+C:** the current tick finishes, a final `stop` record is written, and it exits 130.
- **Last successful check:** every tick records `last_success_tick`, and the `stop` record and printed summary give its tick, result, Gemini time and request ID.
- **Exit codes:** 0 if the run ends on a successful tick, 3 if the last tick failed, 1 for input errors, 2 for a bad command line, 130 after Ctrl+C.

Every trace line is JSON and labels `provider.mode` (`live`, `mocked`, or `replay`), `provider.route`, and `evidence` (`cached`). Traces hold no keys and append.

### Offline replay

`--replay <file>` answers from one recorded model response, with no network and no key. A recording is JSON with `mode`, `recorded_from` (`live relay`, `live gemini`, or `synthetic test fixture`), `model`, `recorded_on`, `elapsed_ms`, `request_id`, `prompt_sha256` and the model's `text`. `prompt_sha256` pins it to one exact prompt, so it cannot answer different evidence (exit 3).

- `cargo run --locked --example record_live -- <seeded-db> <candidate.json> <out.json> <YYYY-MM-DD>` makes **one** live request through a hosted relay (`CLAIMWATCH_API_URL`) and saves the real response. It never retries.
- `cargo run --locked --example synthetic_replay -- <out.json> <YYYY-MM-DD>` writes the labelled **synthetic** fixture. It is not a real response, and the output says so.

## Safety and the Trap Pack

ClaimWatch accepts only strict evidence templates and verifies every model answer against the cached quotes, so hostile text cannot become an edit. Details, limits and what is **not** claimed are in [SAFETY.md](SAFETY.md).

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
