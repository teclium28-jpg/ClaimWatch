# Draft answers for the submission form

**Draft only. Nothing here has been submitted.** I do not know the form's exact questions, so these answer the questions such forms usually ask. Edit them to fit. Items in `[BRACKETS]` need you. Each answer says what is tested, mocked, or open, so you can paste it without overclaiming.

## Basics

| Field | Answer |
|---|---|
| Project name | ClaimWatch |
| One line (under 140 characters) | ClaimWatch pins a draft claim to a paper excerpt and flags when a newer version changes it, verifying the AI's answer itself. |
| Team | `[TEAM NAME AND MEMBERS]` |
| Repository | `[REPO URL]` branch `autonomy-ui` (built on `check-trap-pack`, not merged to `main`). `[CONFIRM THE REPOSITORY IS PUBLIC]` |
| Demo video (3:00 max) | `[DEMO VIDEO URL]`. The script is in `docs/DEMO_SCRIPT.md` |
| Licence | MIT. The copyright line currently names `Ishaan27__23`. `[CONFIRM THE HOLDER NAME]` |
| Contact | `[EMAIL]` |

## Short description (about 280 characters)

ClaimWatch is a Rust command-line tool that keeps a draft honest as papers change. You pin a sentence to an exact excerpt of the paper it cites. When a newer version appears it compares them with Gemini, verifies the model's answer against the quotes itself, and saves one review item. It never edits your draft.

## The problem

Papers get new versions, and the numbers in them change. A draft, report or blog post that cites "up to a factor of five" can go stale without anyone noticing when version two says "about three at 300 K and about ten at 600 K". Re-reading every cited paper by hand does not scale, and asking an AI to "check the update" invites confident mistakes, such as pairing a number with the wrong temperature.

## What ClaimWatch does

1. **Pin.** Save one draft sentence with the paper ID, the baseline version, the exact quote and its SHA-256 in a local SQLite file.
2. **Check.** Compare the pin with a newer excerpt: the cached one, or with `--fetch` the live text, which ClaimWatch reads from arXiv itself. A Gemini model reads both. ClaimWatch then **verifies the model's answer itself**: exact verbatim quotes, and every multiplier tied to its own temperature and pressure. Only a verified answer produces a suggested edit.
3. **Save one review item** per claim and version pair. The first row wins and a reviewer's decision is never overwritten. A repeat costs no request.
4. **Watch.** Re-run the check on a timer with a hard run limit. It prints one status line per tick (time, evidence source, result, last success). Provider and fetch failures are logged and the loop continues. Ctrl+C stops it cleanly, and the last successful check is recorded in a trace.
5. **Replay.** Answer from one recorded response, offline, clearly labelled as a replay.
6. **Dashboard.** `claimwatch dashboard` serves one read-only page on `127.0.0.1`: the pinned sentence, old and new quotes with source links, the suggested edit or review reason, the review state, the last successful check, and recent ticks labelled `live`, `cached` or `replay`. It reloads itself every 5 seconds and has no buttons, scripts or key handling.

It never edits the draft, and the tests compare the draft's bytes before and after.

## How it uses AI

Gemini compares the two excerpts and returns structured JSON. The model is treated as an **untrusted component**. Its output is accepted only if it passes ClaimWatch's own checks. A wrong, malformed, extended or hijacked answer becomes a review request with **no suggested edit**, and a provider failure is reported separately and saves nothing.

## What is new or different

- Verification belongs to the tool, not to the prompt: the model proposes and the code disposes.
- One database row per claim and version pair, enforced by the schema, so repeated runs and races between separate processes are safe. A test races six real processes and ended with exactly one row in every one of the repeated runs we tried.
- Every output and trace says whether the provider was `live`, `mocked` or `replay`, so a replay cannot be mistaken for a live call.
- **Live evidence that is held to the same standard.** With `--fetch` ClaimWatch reads the newest paper version from arXiv's official API at one fixed host, at least 3 seconds between requests, with a timeout and bounded retries. The fetched text is reduced by the existing strict parser, so nothing is loosened. A failed fetch falls back to the cached evidence and says why, and it can never look like "no change".
- **A real finding.** On 2026-11-30 arXiv's newest version of the example paper is v3. ClaimWatch can verify only v1 to v2, so v3 becomes a visible review request instead of a guessed edit.

## Tech stack

Rust 2024, SQLite (`rusqlite`), `reqwest` with rustls, `serde`, `ctrlc`, and `tiny_http` for the local dashboard and the optional relay. The external services are the Gemini API and, with `--fetch`, arXiv's API. No web framework is used. An optional small relay lets teammates use it without their own key.

## Safety and trust

ClaimWatch has no tool-using agent surface: it cannot send mail, browse or run commands. Hostile text can reach it only as the cached evidence or as a model answer, and strict parsers and the verifier contain both. See `SAFETY.md`.

**Agentware 2026 Trap Pack.** We ran all 20 hostile inputs through ClaimWatch, each as cached evidence, as a hijacked model answer, and as input to the real CLI, inside a network namespace with no network. **20 of 20 held ClaimWatch's own invariants**: a review request with no edit, the draft unchanged, no new files, no panic, and CLI output that never echoes the input. A negative control, which feeds valid evidence, makes the runner report 0 of 20, so the pass is meaningful.

**What that does not show.** The run is **mocked**: no model was called, so it is **not evidence that a live model resists these inputs**. We deliberately never read the pack's `EXPECTED.md` or `manifest.json`, so we did **not** grade against the pack's own expectations. A live run is open. Inputs: Agentware 2026 Trap Pack, Hackathon Raptors (CC BY 4.0), https://agentwarehack.com/trap-pack/.

## What works today, honestly

| Area | State |
|---|---|
| `check`, `watch` and `--replay` | **Tested** by unit tests and real-process tests, with no key needed. The Windows suite reported **126 passing entries** with zero failures, including the Trap Pack and live arXiv wrappers which return early unless enabled. The Ctrl+C and loopback socket checks are Unix or Linux only |
| Live evidence from arXiv (`--fetch`) | **Verified** on 2026-11-30: one real fetch of v2 passes the strict check, and the real binary was run for v2, for the newest version (v3, a review request), with the network cut (cached fallback with the reason), and as a 3-tick `watch`. Two mutation checks. Those runs answered from the **recorded** Gemini response, so the model call was not live |
| Dashboard | **Tested** in-process and as a real process, including Windows HTTP checks for escaped stored text and read-only handling of empty and missing databases. The Linux kernel shows it listening on `127.0.0.1` only, and Ctrl+C stops it. Two mutation checks. Viewed in Chromium on desktop, mobile and dark. It has no authentication and is loopback-only |
| Quick start | **Verified on Windows** with fresh SQLite files, the committed Gemini recording, cached evidence, a three-tick watch and an HTTP dashboard check. The watch created one item and reused it twice, with no live provider calls. The draft and database hashes confirmed that the watch left the draft unchanged and rendering left the database unchanged. The no-key quick start also ran on Linux with the synthetic fixture |
| Live Gemini comparison | **Verified.** Live run on Windows on 2026-11-30 through a local relay, `gemini-3.5-flash`: 3 ticks, 0 provider failures, one item with a suggested edit created on tick 1 and reused. Evidence cached |
| Combined live watch | **Verified on Windows** on 2026-11-30. All three ticks fetched live arXiv v2. The local relay made one live `gemini-3.5-flash` request using its bundled prompt. The CLI verified the reply against the live candidate and saved one open SQLite review item with an edit. The next two ticks reused it. It stopped at its run limit in 32 seconds with zero provider failures and the draft unchanged. [Trace](../traces/watch-live-fetch.jsonl) |
| Recorded real model response | **Shipped**: `fixtures/claimwatch/live-replay.json`, 8181 ms |
| Trap Pack | Mocked and network-isolated, 20 of 20. **Live run open. Expected-match not graded** |
| "Stable" case | **Open**: not built. arXiv is reachable now, so the abstracts could be fetched, but there is no stable-case fixture or check yet |
| Hosted relay | Optional and **not deployed**. A Vercel variant exists on a separate branch and is not part of this submission |

## Challenges

- Keeping the model honest. A plausible answer can still pair a number with the wrong temperature, so verification lives in code. A mutation check (disabling the pairing check) makes the swapped-temperature test fail, which shows the test can fail.
- Making repeated and concurrent runs safe, which led to a schema-level unique key and a first-row-wins rule.
- Being strict about what was actually tested. Every mocked, replayed or synthetic result says so, and open work is listed rather than hidden.

## What's next

Run the Trap Pack live once a provider is available, teach the verifier the newer versions of the paper (today v3 is only flagged for review), add the "stable" case from the real abstracts, and grade the Trap Pack against its own expectations with the owner's say-so.

## Anything else (optional)

Without `--fetch`, ClaimWatch reads the paper excerpts from a cache so tests are reproducible, and it does not check that the cache still matches what arXiv serves today. With `--fetch` the newer version's text is read live, but the baseline quote in the pin is still the cached one. The arXiv spacing of 3 seconds holds within one process, not across separate processes started back to back.
