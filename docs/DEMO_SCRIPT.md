# Live demo script

Record one uninterrupted watch from the trigger through the saved review item and the final stop. Target two minutes, with a three-minute maximum. The verified Windows run took 32 seconds and made one Gemini call.

## Before recording

1. Run `cargo build --locked --bins --examples` from the repository root.
2. Start the loopback relay in a separate PowerShell window, with the key entered privately. Use the relay setup in [HANDOVER.md](../HANDOVER.md#live-run-powershell). Keep that window out of the recording.
3. In the window you will record, prepare a fresh database and trace. Leave the watch command ready to run.

```powershell
$env:CLAIMWATCH_API_URL = 'http://127.0.0.1:8080'
$id = Get-Date -Format HHmmssfff
$db = ".\target\demo-$id.sqlite3"
$trace = ".\target\demo-$id.jsonl"
.\target\debug\examples\pin_demo.exe $db
```

The pin shows the claim, exact v1 excerpt, source URL and SHA-256. Start the dashboard in a second terminal with the same database and trace paths. It can show the pin before the watch runs, and the page refreshes every five seconds.

```powershell
.\target\debug\claimwatch.exe dashboard --db $db --trace $trace
```

Copy the actual paths for this run if the second terminal does not have the variables. Open the [local dashboard](http://127.0.0.1:8787/) and keep a screen layout that shows the terminal output as well.

## Record

| Time | Show | Say |
|---|---|---|
| 0:00–0:20 | The pinned sentence, v1 excerpt and citation | “This draft still says the fraction can increase up to five times. We pinned that sentence to the exact excerpt of arXiv version one. ClaimWatch checks whether the newer source still supports it.” |
| 0:20–1:20 | Start the watch using the command below. Keep it in frame through the final summary, with no keyboard input during the run | “This starts a three-tick watch. Each tick fetches arXiv v2. On the first tick, the local relay asks Gemini using its bundled prompt. ClaimWatch checks the answer against the live candidate, then saves one review item. Later ticks reuse the item and save model quota.” |
| 1:20–1:50 | Dashboard with the suggested edit, the two citations, the open state, and the three ticks | “The new claim says about three times at 300 kelvin and ten times at 600, both at one bar. The edit is open for review. The draft stays untouched, and the trace shows where the evidence came from.” |
| 1:50–2:05 | Final watch summary and [the Trap Pack result](../tests/trap-pack/RESULTS.md) | “The watch stopped at its run limit. This demo called Gemini once. We also exercised twenty Trap Pack cases with mocked model answers.” |

```powershell
.\target\debug\claimwatch.exe watch --db $db --claim k2-18b-max-hhe --candidate .\fixtures\claimwatch\arxiv-v2.json --fetch --fetch-version 2 --every 10 --max-runs 3 --trace $trace
```

Show `created_with_edit` on the first tick, `existing` on ticks two and three, and `WATCH_DONE` with `provider_failures=0`. The downloaded candidate is v2, the supported comparison. The repository includes the [combined live trace](../traces/watch-live-fetch.jsonl).

If arXiv fails, the tick says `evidence=cached` and gives a reason. If the provider fails, the tick says `provider_failure`. Describe whichever occurred. The [no-key quick start](../README.md#quick-start-no-key-no-network) is a reproducible fallback with cached evidence and a recorded response. Say “replay” when using it. Keep keys and other terminal windows outside the recording.
