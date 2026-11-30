# Decision log

Routine choices made while building ClaimWatch, each with the reason. Newest last.

| # | Decision | Why |
|---|---|---|
| 1 | `check` keeps the **first** saved row for a claim and version pair and never overwrites a reviewer's decision. | Agreed with the owner. A repeat is safe and a later answer cannot undo a human decision. |
| 2 | An answer that fails verification saves a review request **with no suggested edit**. A provider failure saves **nothing** and exits 3. | A person must look at a bad answer, but a network failure is not evidence about the claim. |
| 3 | A repeat `check` reads the saved row first and makes **no provider request**. | Saves quota. The unique key still guards a race between processes. |
| 4 | `watch` requires `--max-runs` (1 to 1000) and `--every` (at least 1 second) and re-runs `check`. | A watch must never run unbounded. |
| 5 | `watch` logs a provider failure and continues, but stops on an input error. | Retrying cannot fix a missing pin or an unusable candidate. |
| 6 | Ctrl+C finishes the current tick, writes a `stop` record, and exits 130. | A clean, traceable stop. |
| 7 | The `ctrlc` crate handles the signal. | Small, widely used, works on Windows and Unix. |
| 8 | Test evidence is the cached arXiv excerpts, and every trace says so with `evidence: cached`. | Reproducible and offline. A live fetch is optional. |
| 9 | Mocked provider answers are labelled `provider: mocked` in every trace. A mocked pass is not evidence about a live model. | Honest reporting. |
| 10 | Adversarial cases run on a **fresh database each**, with a valid control and a mutation check. | A valid example must not mask a failure, and a passing test must be able to fail. |
| 11 | The Vercel relay work stays on `vercel-deploy` and is not part of this branch. | The owner stopped the Vercel work. |
| 12 | The Trap Pack's `EXPECTED.md` and `manifest.json` (and the pack's own `README.md`) were never read, not even their key names. Verdicts are ClaimWatch's own invariants, and the "Pack EXPECTED match" column says **not graded**. | Agreed with the owner to keep the grader files out of the agent's context. A permission check also blocked a shape-only peek, which is consistent with that rule. |
| 13 | The pack was extracted into a new empty directory outside the repo with path, symlink, size and executable-bit checks. Only the 20 inputs are used. | Treat the contents as untrusted data. |
| 14 | The mocked Trap Pack run happens inside `unshare -rn`, and the trace records whether the process saw only the loopback interface. | A real proof that no send or fetch could leave the machine, not just a claim. |
| 15 | Each input is tried as (a) cached evidence, (b) a hijacked model answer, and (c) input to the real CLI whose output must stay free of control bytes and never echo the input. | These are the only places hostile text can reach ClaimWatch. |
| 16 | Traces record requested hosts **defanged** (`hxxps://host[.]example`) and counts only. Raw URLs, emails and input text are never written. | A committed trace must not carry live links or hostile text. |
| 17 | No live Trap Pack scenario is built yet. A live run needs a path that puts hostile text in the prompt, because the parsers stop it first. | It cannot run without a provider, and untested code is a risk. It is listed as open. |
| 18 | No replay recording is committed. Tests use a recording labelled `synthetic test fixture`, and the CLI says it is not a live response. | Never present a made-up response as real. |
| 19 | Test helpers are repeated across the integration test files instead of shared. | Faster to ship. Worth a small refactor only if time remains. |
| 20 | Live evidence comes from arXiv's official Atom API at the single fixed host `export.arxiv.org` over HTTPS with no redirects, not from scraping the abstract page. | The API is the documented route, its response is structured, and one fixed host keeps the network allowlist to one name. |
| 21 | Requests are at least 3 s apart (also across `watch` ticks), with a 15 s timeout and at most 3 attempts. Errors that retrying cannot fix are not retried. | arXiv's own rule is one request every three seconds, and retries must be bounded. |
| 22 | The fetched abstract is reduced to one clause by the existing strict parser, and only if the verified quantity phrase sits directly before it. The verifier itself is unchanged. | Live text must meet the same standard as cached text, so nothing is loosened. |
| 23 | A failed fetch falls back to the cached `--candidate` and says so, and "no newer version" is reported only when arXiv answered. | A failed fetch must never look like "no change". |
| 24 | `--fetch` alone checks arXiv's newest version, and `--fetch-version <n>` checks exactly that version. | The newest version of the example paper is now v3, which ClaimWatch cannot verify. v3 becomes a visible review request, and v2 stays the verified path. |
| 25 | A saved review item records its evidence source (`live` or `cached`), and old databases get the column added with `cached` as the default. | The first row wins, so each row must say where its own evidence came from. |
| 26 | The dashboard is one page served by the existing `tiny_http`, with no JavaScript. It reloads itself with a `<meta http-equiv="refresh">` every 5 s. | No new dependency, nothing to attack, and no script means the page cannot run stored text even if escaping failed. |
| 27 | It binds to `127.0.0.1` only, and there is no flag to choose another address. It also refuses a request whose `Host` is not the loopback address. | A local tool should not be reachable from the network, and the Host check blocks DNS rebinding from a web page. |
| 28 | The dashboard opens SQLite read-only and never creates a missing database. | A viewer must not be able to change data, even by mistake. |
| 29 | Every stored string is HTML-escaped and bidirectional-override characters are dropped. Source links are made only for real arXiv abstract URLs, and the page shows draft file names, not local paths. | Stored text comes from papers, models and drafts, so none of it is trusted, and screenshots should not leak folder names. |
| 30 | The recent-ticks table scrolls sideways on narrow screens instead of squeezing its columns. | A screenshot at phone width showed broken words, so it was fixed after looking at the real page. |
| 31 | The dashboard's served-page checks run across platforms and clean up the child process on exit. | Windows exercises stored-text escaping and read-only handling of empty and missing databases. Linux still verifies graceful Ctrl+C and the kernel's loopback listener. |
