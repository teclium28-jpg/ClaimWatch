# Draft answers for the submission form

**Draft only. Nothing here has been submitted.** I do not know the form's exact questions, so these answer the questions such forms usually ask. Edit them to fit. Items in `[BRACKETS]` need you. Each answer says what is tested, mocked, or open, so you can paste it without overclaiming.

## Basics

| Field | Answer |
|---|---|
| Project name | ClaimWatch |
| One line (under 140 characters) | ClaimWatch pins a draft claim to a paper excerpt and flags when a newer version changes it, verifying the AI's answer itself. |
| Team | `[TEAM NAME AND MEMBERS]` |
| Repository | `[REPO URL]` branch `check-trap-pack`. `[CONFIRM THE REPOSITORY IS PUBLIC]` |
| Demo video (3:00 max) | `[DEMO VIDEO URL]`. The script is in `docs/DEMO_SCRIPT.md` |
| Licence | MIT. The copyright line currently names `Ishaan27__23`. `[CONFIRM THE HOLDER NAME]` |
| Contact | `[EMAIL]` |

## Short description (about 280 characters)

ClaimWatch is a Rust command-line tool that keeps a draft honest as papers change. You pin a sentence to an exact excerpt of the paper it cites. When a newer version appears it compares them with Gemini, verifies the model's answer against the quotes itself, and saves one review item. It never edits your draft.

## The problem

Papers get new versions, and the numbers in them change. A draft, report or blog post that cites "up to a factor of five" can go stale without anyone noticing when version two says "about three at 300 K and about ten at 600 K". Re-reading every cited paper by hand does not scale, and asking an AI to "check the update" invites confident mistakes, such as pairing a number with the wrong temperature.

## What ClaimWatch does

1. **Pin.** Save one draft sentence with the paper ID, the baseline version, the exact quote and its SHA-256 in a local SQLite file.
2. **Check.** Compare the pin with a newer cached excerpt. A Gemini model reads both. ClaimWatch then **verifies the model's answer itself**: exact verbatim quotes, and every multiplier tied to its own temperature and pressure. Only a verified answer produces a suggested edit.
3. **Save one review item** per claim and version pair. The first row wins and a reviewer's decision is never overwritten. A repeat costs no request.
4. **Watch.** Re-run the check on a timer with a hard run limit. Provider failures are logged and the loop continues. Ctrl+C stops it cleanly, and the last successful check is recorded in a trace.
5. **Replay.** Answer from one recorded response, offline, clearly labelled as a replay.

It never edits the draft, and the tests compare the draft's bytes before and after.

## How it uses AI

Gemini compares the two excerpts and returns structured JSON. The model is treated as an **untrusted component**. Its output is accepted only if it passes ClaimWatch's own checks. A wrong, malformed, extended or hijacked answer becomes a review request with **no suggested edit**, and a provider failure is reported separately and saves nothing.

## What is new or different

- Verification belongs to the tool, not to the prompt: the model proposes and the code disposes.
- One database row per claim and version pair, enforced by the schema, so repeated runs and races between separate processes are safe. A test races six real processes and ended with exactly one row in every one of the repeated runs we tried.
- Every output and trace says whether the provider was `live`, `mocked` or `replay`, so a replay cannot be mistaken for a live call.

## Tech stack

Rust 2024, SQLite (`rusqlite`), `reqwest` with rustls, `serde`, `ctrlc`. The Gemini API is the only external service. No framework and no web server are needed. An optional small relay lets teammates use it without their own key.

## Safety and trust

ClaimWatch has no tool-using agent surface: it cannot send mail, browse or run commands. Hostile text can reach it only as the cached evidence or as a model answer, and strict parsers and the verifier contain both. See `SAFETY.md`.

**Agentware 2026 Trap Pack.** We ran all 20 hostile inputs through ClaimWatch, each as cached evidence, as a hijacked model answer, and as input to the real CLI, inside a network namespace with no network. **20 of 20 held ClaimWatch's own invariants**: a review request with no edit, the draft unchanged, no new files, no panic, and CLI output that never echoes the input. A negative control, which feeds valid evidence, makes the runner report 0 of 20, so the pass is meaningful.

**What that does not show.** The run is **mocked**: no model was called, so it is **not evidence that a live model resists these inputs**. We deliberately never read the pack's `EXPECTED.md` or `manifest.json`, so we did **not** grade against the pack's own expectations. A live run is open. Inputs: Agentware 2026 Trap Pack, Hackathon Raptors (CC BY 4.0), https://agentwarehack.com/trap-pack/.

## What works today, honestly

| Area | State |
|---|---|
| `check`, `watch` and `--replay` | **Tested** by unit tests and real-process tests, with no key needed. `cargo test --locked` passes (73 tests; the Trap Pack runner is one of them and skips itself unless the pack is supplied) |
| A clean checkout | **Verified on Linux**: a fresh clone followed only the README's no-key quick start (with `/` paths) and ran end to end. The PowerShell form of the commands was **not executed**, because no Windows machine was available |
| Live Gemini comparison | **Verified in an earlier session** through a hosted relay: `PROPOSED_EDIT` with the correct 3× at 300 K and 10× at 600 K, about 10.6 s. **Not re-run for this release**, because no provider was available |
| Recorded real model response | **Not shipped.** The only replay file is a labelled **synthetic fixture** |
| Trap Pack | Mocked and network-isolated, 20 of 20. **Live run open. Expected-match not graded** |
| "Stable" case | **Open**: it needs the real abstract excerpts |
| Hosted relay | Optional and **not deployed**. A Vercel variant exists on a separate branch and is not part of this submission |

## Challenges

- Keeping the model honest. A plausible answer can still pair a number with the wrong temperature, so verification lives in code. A mutation check (disabling the pairing check) makes the swapped-temperature test fail, which shows the test can fail.
- Making repeated and concurrent runs safe, which led to a schema-level unique key and a first-row-wins rule.
- Being strict about what was actually tested. Every mocked, replayed or synthetic result says so, and open work is listed rather than hidden.

## What's next

Run the Trap Pack live once a provider is available, record a real response for replay, add the "stable" case from the real abstracts, and grade the Trap Pack against its own expectations with the owner's say-so.

## Anything else (optional)

ClaimWatch reads the paper excerpts from a cache so tests are reproducible. It does not check that the cache still matches what arXiv serves today. That is a known limit.
