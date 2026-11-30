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
