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
