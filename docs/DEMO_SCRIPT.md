# Demo script (3:00 maximum)

Everything below runs **offline with no key**, using a labelled replay of a real recorded Gemini response. Say so on camera. The commands are PowerShell. Use `/` for paths on macOS or Linux.

**Before recording:** run `cargo build --locked --bins --examples` once so nothing compiles on camera, delete `target\claimwatch-demo.sqlite3` and `target\claimwatch-demo-watch.sqlite3`, make the terminal font large, and open `tests/trap-pack/RESULTS.md` in a second window.

Measured on the build machine: each command below finishes in well under a second, except `watch`, which takes about 2 seconds because of its 1-second ticks.

| Time | On screen | Say |
|---|---|---|
| 0:00 to 0:20 | The README title, then the one-line pitch | "Papers get new versions. A draft that says 'up to a factor of five' goes quietly stale when version two says 'about three at 300 kelvin and about ten at 600'. ClaimWatch catches that, and it never edits your draft." |
| 0:20 to 0:45 | `cargo run --locked --example pin_demo -- .\target\claimwatch-demo.sqlite3` | "First I pin one sentence of a draft to the exact excerpt of the paper it cites. ClaimWatch stores the sentence, the paper version, the exact quote and its SHA-256 in a local SQLite file." |
| 0:45 to 1:35 | `cargo run --locked -- check --db .\target\claimwatch-demo.sqlite3 --claim k2-18b-max-hhe --candidate .\fixtures\claimwatch\arxiv-v2.json --replay .\fixtures\claimwatch\live-replay.json` and point at the `REVIEW_ITEM_CREATED`, the suggested edit, and the last line | "Now the check. A model compares version one and version two, but I do not trust its answer. ClaimWatch verifies it: exact quotes, and every multiplier paired with its own temperature. It passes, so one review item is saved with the suggested edit: three times at 300 kelvin, ten times at 600. This run replays a real Gemini response we recorded today, and the output says it is not live. The paper excerpts are cached." |
| 1:35 to 1:55 | Run the same `check` again and point at `REVIEW_ITEM_EXISTS` | "Run it again: same item, no new request. The first row wins, and a reviewer's decision is never overwritten." |
| 1:55 to 2:20 | `cargo run --locked --example pin_demo -- .\target\claimwatch-demo-watch.sqlite3`, then `cargo run --locked -- watch --db .\target\claimwatch-demo-watch.sqlite3 --claim k2-18b-max-hhe --candidate .\fixtures\claimwatch\arxiv-v2.json --every 1 --max-runs 3 --trace .\traces\watch-demo.jsonl --replay .\fixtures\claimwatch\live-replay.json` | "Watch repeats the check on a timer. It needs a hard run limit, logs a provider failure and keeps going, stops cleanly on Control-C, and records the last successful check in a trace." |
| 2:20 to 2:50 | `tests/trap-pack/RESULTS.md`: the mode line and the 20-row table | "We ran the Agentware Trap Pack, twenty hostile inputs, through ClaimWatch with the network switched off. All twenty held our invariants. To be clear, that is a mocked run. It shows our parsers and verifier contain hostile text. It does not show that a live model resists it." |
| 2:50 to 3:00 | The README status table | "Live, mocked and open are written down in the README. ClaimWatch: trust, but verify the model." |

## Rules for the recording

- Never call a replay live. The replay is a real recorded response, and the evidence is cached. For a live moment, show a real `watch` run with a provider configured, and say so.
- Do not show the Trap Pack's input files or its `EXPECTED` files. Show only `RESULTS.md`.
- Never put a key on screen. If a key is set, do not run `env` or `set`.

## If something breaks

| Problem | Do this |
|---|---|
| A command fails to start | Show `cargo test --locked`, which needs no key, and read the pass count from the terminal |
| `REVIEW_ITEM_EXISTS` appears on the first `check` | The database was not deleted. Delete `target\claimwatch-demo.sqlite3` and run `pin_demo` again |
| Running short on time | Cut the `watch` section (1:55 to 2:20) and say it in one sentence |

## Length check

The spoken words total 266, counted from the table above. At a relaxed 140 words a minute that is about 1:55, which leaves about 65 seconds for the commands and pauses, inside the 3:00 limit. Every row's narration fits its own time slot at that pace. The closing slot is the tightest, at about 7 seconds of speech in 10.
