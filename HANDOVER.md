# ClaimWatch handover (for Ishaan, using Codex)

Written 30 Nov 2026, about 14:55 IST. **Deadline: 23:30 IST (18:00 UTC).** Internal freeze 19:30, target submission 22:40.

## Start here

```powershell
git fetch origin
git switch autonomy-ui
cargo test --locked
```

On Windows you need the Visual Studio C++ Build Tools. If `cargo` is not found, add the toolchain's `bin` folder under `$HOME\.rustup\toolchains` to `PATH`.

Read `AGENT.md` (agent rules; Codex may not load it by itself), then `README.md`, `SAFETY.md` and `DECISIONS.md`.

## Branches

| Branch | Tip when written | Meaning |
|---|---|---|
| `autonomy-ui` | `7e218c4` plus this file | **Latest work. Use this.** Contains `check-trap-pack` |
| `check-trap-pack` | `ac23a73` | check, watch, replay, Trap Pack, live recording |
| `Ishaan-Latest` | `7040683` | Earlier base, already contained in `autonomy-ui` |
| `vercel-deploy` | `7f601d3` | Paused hosting experiment. Not part of the entry |
| `main` | `52e2577` | Starter files only. **Merge still needed** |

## What exists

- `pin_demo` example: pins the draft sentence to v1 evidence.
- `check`, `watch`: strict verification, one review item per claim and version pair, read-only draft.
- `--fetch`, `--fetch-version`: live arXiv evidence with cached fallback.
- `--replay`: `fixtures/claimwatch/live-replay.json` is a real `gemini-3.5-flash` response.
- `dashboard`: read-only page on `127.0.0.1:8787`.
- Trap Pack results in `tests/trap-pack/`; docs in `docs/`.

## Evidence so far

| Item | State |
|---|---|
| Tests on `7e218c4` | 128 passed on Linux, fmt and Clippy clean (reported by the Claude Code session) |
| Tests on Windows | 126 passing entries on `autonomy-ui` (two opt-in test wrappers returned early), zero failures. Strict Clippy and the no-key README workflow passed |
| Live model | Windows, local relay: 3-tick watch, 0 failures, cached evidence (`traces/watch-live.jsonl`) |
| Live arXiv | Linux runs with the **recorded** model response (`traces/watch-fetch.jsonl`) |
| Dashboard | Windows HTTP checks passed, including a populated replay watch and unchanged database bytes |
| Trap Pack | 20/20 **mocked only**. Not graded against `EXPECTED` |

**Combined live run verified:** on Windows, all three ticks fetched live arXiv v2. One live Gemini call created a verified review item, and the remaining ticks reused it. See [the trace](traces/watch-live-fetch.jsonl).

## Open limits (keep these disclosed)

- One paper and one claim pattern. arXiv's latest is v3, which gives a review request; `--fetch-version 2` is the verified path.
- No model tool calling, no accept/reject command, no stable-case check.
- No live Trap Pack run.
- Dashboard has no authentication; local only.

## To do (IST)

1. **Now:** confirm both registrations and find the submission form (kickoff mail or Discord; https://tally.so/r/zEjvlg is listed as the registration link).
2. **Complete:** Windows tests, Clippy and no-key README workflow.
3. **Complete:** combined live `--fetch --fetch-version 2` watch and committed trace.
4. **By 19:30:** merge `autonomy-ui` into `main`, tag a release.
5. **By 21:30:** record the video (max 3:00, one complete unattended run). Script: `docs/DEMO_SCRIPT.md`.
6. **By 22:40:** submit, open the links signed out, save the receipt.

Also agree the copyright holder in `LICENSE` (currently `Ishaan27__23`).

## Live run (PowerShell)

Use your own key. Never paste it into chat or commit it.

Window 1:

```powershell
$k = Read-Host 'Gemini API key' -AsSecureString
$env:GEMINI_API_KEY = [pscredential]::new('g', $k).GetNetworkCredential().Password
$env:GEMINI_MODEL = 'gemini-3.5-flash'
cargo run --locked --bin claimwatch-server
```

Window 2:

```powershell
$env:CLAIMWATCH_API_URL = 'http://127.0.0.1:8080'
$id = Get-Date -Format HHmmssfff
$db = ".\target\live-$id.sqlite3"
$trace = ".\target\watch-live-fetch-$id.jsonl"
cargo run --locked --example pin_demo -- $db
cargo run --locked -- watch --db $db --claim k2-18b-max-hhe --candidate .\fixtures\claimwatch\arxiv-v2.json --fetch --fetch-version 2 --every 10 --max-runs 3 --trace $trace
cargo run --locked -- dashboard --db $db --trace $trace
```

Check the trace says live evidence and a live provider before claiming either.

## Prompt to give Codex

```text
Read HANDOVER.md, AGENT.md, README.md and SAFETY.md on branch autonomy-ui. Run cargo test --locked and report real results. Never print or commit keys, never fabricate a live response, and label every result live, cached, replay or mocked. Ask before merging, tagging, pushing to main or submitting.
```
