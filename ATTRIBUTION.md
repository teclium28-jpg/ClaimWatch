# Attribution

## Agentware 2026 Trap Pack

The hostile inputs used by `tests/trap_pack.rs` come from the **Agentware 2026 Trap Pack, Hackathon Raptors**, licensed **CC BY 4.0**: <https://agentwarehack.com/trap-pack/>. The licence is as stated by the project owner. It could not be checked from the build environment.

- **No pack files are redistributed here.** The repository holds only results and sanitized traces derived from running them: file names, categories, SHA-256 hashes, counts, timings and defanged host names. The inputs, `EXPECTED.md` and `manifest.json` are not included.
- The inputs were not modified. They were only run.
- The pack zip used for the committed results has SHA-256 `4da3e72c814b42d6537c049775c1110d4caaff4c9090fe65ea2224ad86452c0b`.

## arXiv sources

The fixtures under `fixtures/claimwatch/` quote short excerpts of the abstracts of arXiv paper 2609.04318 so ClaimWatch can verify a model's answer against exact text:

- v1: <https://arxiv.org/abs/2609.04318v1>
- v2: <https://arxiv.org/abs/2609.04318v2>

See those pages for the authors and the terms that apply. The draft sentence in `fixtures/claimwatch/draft.md` is synthetic.

## Software

ClaimWatch is MIT licensed (see `LICENSE`). It depends on open-source Rust crates, each under its own licence (see `Cargo.toml` and `Cargo.lock`). It calls the Google Gemini API when you provide a key. It is not affiliated with or endorsed by Google, arXiv, Agentware or Hackathon Raptors.
