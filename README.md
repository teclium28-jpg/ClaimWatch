# ClaimWatch

ClaimWatch is a Rust terminal app. Its `smoke` command sends a short greeting prompt to Gemini and reports how long the verified response took.

## Windows PowerShell

From the ClaimWatch folder, run help and the tests:

```powershell
cargo run -- --help
cargo test
```

The tests use fake responses and loopback networking. Once Cargo has downloaded the dependencies, `cargo test --offline` runs without internet access or Gemini credentials.

ClaimWatch reads process environment variables. `.env.example` is a template. Set both values in the PowerShell session that will run `claimwatch`:

```powershell
$geminiKey = Read-Host 'Gemini API key' -AsSecureString
$env:GEMINI_API_KEY = [pscredential]::new('gemini', $geminiKey).GetNetworkCredential().Password
Remove-Variable geminiKey
$env:GEMINI_MODEL = Read-Host 'Gemini model ID available to your key'

cargo build
.\target\debug\claimwatch.exe smoke
```

Success prints `GEMINI_OK model=<model> elapsed_ms=<number>`. The elapsed time covers the request and response validation.

## Offline pin demo

Run this twice against the same SQLite file in PowerShell.

```powershell
cargo run --locked --example pin_demo -- .\target\claimwatch-pin.sqlite3
```

Both runs print the same claim, draft line, and evidence after closing and reopening the database. The draft path varies by checkout.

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

The Markdown is synthetic. The two JSON fixtures hold cached excerpts from the versioned arXiv abstracts. The pin stores the unique claim ID, draft path, one-based line number, exact sentence, paper ID, baseline version and URL, exact baseline excerpt, and the SHA-256 of the excerpt's UTF-8 bytes. An identical save reuses the stored row. The example loads the candidate from its JSON fixture and pairs it with the pin when the paper matches and the candidate is newer. Once dependencies are cached, the example also works with `--offline`.

## Compare the saved pin with Gemini

Use the same PowerShell environment variables as `smoke`. Seed the database once, then pass its path to the comparison example.

```powershell
cargo run --locked --offline --example pin_demo -- .\target\claimwatch-comparison.sqlite3
cargo run --locked --offline --example compare_demo -- .\target\claimwatch-comparison.sqlite3
```

The comparison opens SQLite read-only and sends one Gemini request containing the pinned sentence and both evidence excerpts. Cargo's `--offline` flag applies to the build. The comparison itself needs access to Gemini. The file `arxiv-v2-comparison-prefix.txt` supplies the quantity phrase verified in the [v2 abstract](https://arxiv.org/abs/2609.04318v2).

Expected output starts with `PROPOSED_EDIT` and the following sentence.

> Composition gradients can increase K2-18 b's maximum hydrogen-helium mass fraction by about 3× at 300 K and about 10× at 600 K, both at 1 bar.

The example also prints the reason, both versioned source URLs, and the Gemini request time. `NEEDS_REVIEW` reports an evidence or model-answer problem without producing a sentence. Provider failures such as a timeout print a separate error.

## Save a review item

`check` compares a saved pin with a newer cached excerpt and saves at most one review item for that claim and version pair. Seed the database with `pin_demo`, then run it. It uses the hosted relay when `CLAIMWATCH_API_URL` is set, otherwise your local Gemini variables.

```powershell
cargo run --locked --example pin_demo -- .\target\claimwatch-review.sqlite3
cargo run --locked -- check --db .\target\claimwatch-review.sqlite3 --claim k2-18b-max-hhe --candidate .\fixtures\claimwatch\arxiv-v2.json
```

| Result | What is saved | Exit code |
|---|---|---|
| Verified change | One `open` item with the suggested edit, both exact quotes and links, and the reason | 0 |
| Answer that fails verification | One `open` item with **no** suggested edit, so a person reviews it | 0 |
| Same claim and versions again | Nothing. The saved item is printed as `REVIEW_ITEM_EXISTS` without a provider request | 0 |
| Provider failure or timeout | Nothing. It prints `PROVIDER_FAILURE` and stays distinct from a review request | 3 |
| Bad input, missing pin, or database error | Nothing | 1 |
| Bad command line | Nothing | 2 |

The `review_items` table has `UNIQUE (claim_id, baseline_version, candidate_version)`, so a repeat is safe even from separate processes. The first row wins and a later run never overwrites a reviewer's `accepted` or `rejected` decision. The provider call happens outside the write transaction. The draft is only read and is never modified.

## Watch a claim on a timer

`watch` re-runs `check` every few seconds and writes a JSONL trace. It always needs `--max-runs` (1 to 1000) and `--every` (at least 1 second), so it can never run unbounded.

```powershell
cargo run --locked -- watch --db .\target\claimwatch-review.sqlite3 --claim k2-18b-max-hhe --candidate .\fixtures\claimwatch\arxiv-v2.json --every 60 --max-runs 10 --trace .\traces\watch-k2-18b.jsonl
```

- **Cost:** once a review item is saved, later ticks return it without a provider request, so a long watch costs one request per version pair.
- **Provider failures:** a timeout or an unreachable provider is logged as `provider_failure` and the next tick still runs. Nothing is saved for a failed tick.
- **Input errors:** a missing pin or an unusable candidate stops the watch, because retrying cannot fix it.
- **Ctrl+C:** the current tick finishes, a final `stop` record is written, and it exits with code 130.
- **Last successful check:** every tick records `last_success_tick`, and the `stop` record and the printed summary give the tick, result, Gemini time, and request ID of the last successful check.
- **Exit codes:** 0 when the run ends with a successful tick, 3 when the last tick failed, 1 for input errors, 2 for a bad command line, and 130 after Ctrl+C.

Each trace line is JSON. `provider.mode` says `live`, `mocked`, or `replay`, `provider.route` says `relay` or `direct`, and `evidence` says `cached`. The trace holds no keys. It appends, so repeated runs share one history.

## Offline replay

`check` and `watch` accept `--replay <file>` to answer from one recorded model response. It needs no network and no key, and every output and trace line says `replay`, so it is never mistaken for a live call.

```powershell
cargo run --locked -- check --db .\target\claimwatch-review.sqlite3 --claim k2-18b-max-hhe --candidate .\fixtures\claimwatch\arxiv-v2.json --replay .\path\to\recording.json
```

A recording is a small JSON file: `mode` (`replay`), `recorded_from` (`live relay`, `live gemini`, or `synthetic test fixture`), `model`, `recorded_on` (`YYYY-MM-DD`), `elapsed_ms`, `request_id`, `prompt_sha256`, and the model's `text`. `prompt_sha256` pins it to one exact prompt, so a recording cannot answer different evidence. ClaimWatch refuses it and exits 3.

- **Real recordings:** `cargo run --locked --example record_live -- <seeded-db> <candidate.json> <out.json> <YYYY-MM-DD>` makes one live request through the hosted relay (`CLAIMWATCH_API_URL`) and saves the real response. It never retries.
- **None is shipped yet.** This repository does not include a real recorded response. The tests use a recording labelled `synthetic test fixture`, which the output flags as **not a live model response**. A replay of a fixture proves the plumbing, not any model's behaviour.

## Shared Gemini access

Use the hosted mode on teammate or judge PCs. Paste the deployed service's HTTPS URL into PowerShell and run the demo from the ClaimWatch folder in the same session.

```powershell
$env:CLAIMWATCH_API_URL = 'https://YOUR-SERVICE.onrender.com'
cargo run --locked -- smoke
cargo run --locked --example pin_demo -- .\target\claimwatch-comparison.sqlite3
cargo run --locked --example compare_demo -- .\target\claimwatch-comparison.sqlite3
```

Hosted clients only need the service URL. Keep `GEMINI_API_KEY` and `GEMINI_MODEL` on the server. With no service URL set, the CLI uses its local Gemini configuration. Hosted comparison uses the bundled K2-18 b evidence and the client checks the model's answer against its saved pin.

### Deploy the service

Create a Render Blueprint from this repo and select `Ishaan-Latest`. The checked-in `render.yaml` configures a Rust web service with `GEMINI_MODEL=gemini-3.1-flash-lite`. When Render prompts for variables, enter `GEMINI_API_KEY` privately. The server requires outbound HTTPS to `generativelanguage.googleapis.com:443`. Once `/health` returns `{"status":"ok"}`, run the shared-mode commands on a second machine to check Gemini access.

For the judge-PC check, open PowerShell on a second machine. Clear any local Gemini credentials in that window, then run the shared-mode commands above with the deployed URL. Expect `GEMINI_OK` from smoke and `PROPOSED_EDIT` from the seeded K2-18 b comparison. Both commands should print a request ID.

```powershell
Remove-Item Env:GEMINI_API_KEY,Env:GEMINI_MODEL -ErrorAction SilentlyContinue
```

For local development, run `cargo run --locked --bin claimwatch-server` in a PowerShell session that has the Gemini variables. In a second session, use `http://127.0.0.1:8080` as `CLAIMWATCH_API_URL`.

### Troubleshoot the shared service

- Check `/health` first. It checks the relay process. Run `smoke` to check its Gemini connection.
- Share the CLI request ID with whoever can see the server logs. The logs report the route, model, elapsed time, and upstream error category. A healthy relay with a failed `smoke` points to the upstream connection, key, model, or quota.
- Hosted smoke gives Gemini 30 seconds, hosted comparison gives it 35 seconds, and the CLI gives the relay 45 seconds. The relay accepts one Gemini call at a time, up to six per minute and 60 per process. Restarting the service resets these in-memory limits.
- The original `gemini-3.6-flash` model returned HTTP 503 on a direct generation request. Both relay routes succeeded with `gemini-3.1-flash-lite`. If Gemini returns another 503, the host should check model availability and retry smoke before running the full comparison.
- A temporary Cloudflare URL depends on the machine running the relay and tunnel. Use the Render service URL for the judges. On the temporary relay host, find the current log path in `target/claimwatch-public-relay.json` and search that log for the request ID.
