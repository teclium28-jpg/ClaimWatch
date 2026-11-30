# Demo script (3:00 maximum)

The evidence is **live from arXiv** and the model answer is a **replay of a real recorded Gemini response**. Say both on camera, because the output labels both. You need internet access to `export.arxiv.org` and no Gemini key. The commands are PowerShell. Use `/` for paths on macOS or Linux.

**Before recording**
1. Run `cargo build --locked --bins --examples` once so nothing compiles on camera.
2. Delete `target\claimwatch-demo.sqlite3` and `target\claimwatch-demo-watch.sqlite3`.
3. Seed the watch database and add the newest arXiv version (v3) to it, so the dashboard has both an edit and a review request:
   ```powershell
   cargo run --locked --example pin_demo -- .\target\claimwatch-demo-watch.sqlite3
   cargo run --locked -- check --db .\target\claimwatch-demo-watch.sqlite3 --claim k2-18b-max-hhe --candidate .\fixtures\claimwatch\arxiv-v2.json --fetch --replay .\fixtures\claimwatch\live-replay.json
   ```
4. Make the terminal font large, open `tests/trap-pack/RESULTS.md` in a second window, and have a browser ready.

Measured on the build machine: `pin_demo` and the repeated `check` are instant, a `check --fetch` takes about one second (one arXiv request), and `watch` with two ticks takes about 4 seconds because of the 3-second spacing arXiv asks for.

| Time | On screen | Say |
|---|---|---|
| 0:00 to 0:20 | The README title, then the one-line pitch | "Papers get new versions. A draft that says 'up to a factor of five' goes quietly stale when version two says 'about three at 300 kelvin and about ten at 600'. ClaimWatch catches that, and it never edits your draft." |
| 0:20 to 0:40 | `cargo run --locked --example pin_demo -- .\target\claimwatch-demo.sqlite3` | "I pin one draft sentence to the exact excerpt of the paper it cites: the version, the quote and its SHA-256, in a local SQLite file." |
| 0:40 to 1:25 | `cargo run --locked -- check --db .\target\claimwatch-demo.sqlite3 --claim k2-18b-max-hhe --candidate .\fixtures\claimwatch\arxiv-v2.json --fetch --fetch-version 2 --replay .\fixtures\claimwatch\live-replay.json`. Point at `Evidence live (arXiv v2)`, the suggested edit, and the last line | "Now the check, and this time ClaimWatch reads version two from arXiv itself: one polite request, marked live. A model compares the versions, but I do not trust its answer, so ClaimWatch verifies it against the live text. It passes: three times at 300 kelvin, ten times at 600. The model answer replays a real Gemini run we recorded, and the output says so." |
| 1:25 to 1:40 | Run the same `check` again and point at `REVIEW_ITEM_EXISTS` | "Run it again: same item, no new request. The first row wins." |
| 1:40 to 2:05 | `cargo run --locked -- watch --db .\target\claimwatch-demo-watch.sqlite3 --claim k2-18b-max-hhe --candidate .\fixtures\claimwatch\arxiv-v2.json --fetch --fetch-version 2 --every 3 --max-runs 2 --trace .\target\demo-watch.jsonl --replay .\fixtures\claimwatch\live-replay.json`. Point at the two status lines | "Watch repeats this on a timer. It has a hard run limit, prints one status line per tick with the time, the evidence source, the result and the last success, and it keeps going if a fetch fails." |
| 2:05 to 2:35 | `cargo run --locked -- dashboard --db .\target\claimwatch-demo-watch.sqlite3 --trace .\target\demo-watch.jsonl`, then open `http://127.0.0.1:8787/` and scroll slowly | "A read-only dashboard, local only, with no buttons. It shows the pinned sentence, the old and new quotes with links, the edit or the review reason, and each tick labelled live, cached or replay. The newest arXiv version is v3. We cannot verify that yet, so it is a review request, not an edit." |
| 2:35 to 2:52 | `tests/trap-pack/RESULTS.md`: the mode line and the 20-row table | "We ran the Agentware Trap Pack, twenty hostile inputs, with the network off. All twenty held our invariants. That is a mocked run: it does not show a live model resists them." |
| 2:52 to 3:00 | The README status table | "Live, mocked and open are in the README. Trust, but verify the model." |

## Rules for the recording

- Say what is live and what is not: the **evidence** is live from arXiv, and the **model answer** is a recording. Never call the replay a live Gemini call.
- Do not show the Trap Pack's input files or its `EXPECTED` files. Show only `RESULTS.md`.
- Never put a key on screen. No key is needed for this demo.
- Stop the dashboard with Ctrl+C when you are done.

## If something breaks

| Problem | Do this |
|---|---|
| arXiv is slow or blocked | That is a feature: the command falls back to the cached excerpt and prints `Evidence cached (arXiv fetch failed: ...)` with the reason. Show it, or drop `--fetch` and say the evidence is cached |
| A command fails to start | Show `cargo test --locked`, which needs no key and no network, and read the pass count from the terminal |
| `REVIEW_ITEM_EXISTS` appears on the first `check` | The database was not deleted. Delete `target\claimwatch-demo.sqlite3` and run `pin_demo` again |
| Port 8787 is busy | Add `--port 8788` to the dashboard command and open that port |
| Running short on time | Cut the `watch` row (1:40 to 2:05) and say it in one sentence |

## Length check

The spoken words total 279, counted from the table above. At a relaxed 140 words a minute that is about 2:00 of speech, which leaves about a minute for the commands and pauses, inside the 3:00 limit. Every row's narration fits its own time slot at that pace. The tightest is the closing row, at about 5.6 seconds of speech in 8.
