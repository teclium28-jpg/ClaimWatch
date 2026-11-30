//! Writes a SYNTHETIC replay recording so ClaimWatch can be tried with no key.
//!
//! The file is labelled `synthetic test fixture` and `check --replay` says it is
//! NOT a live model response. It is the answer a correct model would give for the
//! bundled K2-18 b evidence. It is never a real model response. Real ones come
//! from `examples/record_live.rs`.
//!
//! Usage: synthetic_replay <out.json> <YYYY-MM-DD>

use claimwatch::gemini::Generated;
use claimwatch::pin::{load_source, save_pin};
use claimwatch::review::{check_with, open_database};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::{env, fs, process::ExitCode, time::Duration};

const CLAIM: &str = "k2-18b-max-hhe";

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let [out_path, date] = args.as_slice() else {
        eprintln!("Usage: synthetic_replay <out.json> <YYYY-MM-DD>");
        return ExitCode::from(2);
    };
    match write(Path::new(out_path), date) {
        Ok(()) => {
            println!("Wrote {out_path} (synthetic test fixture, not a live model response)");
            ExitCode::SUCCESS
        }
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::FAILURE
        }
    }
}

fn write(out_path: &Path, date: &str) -> Result<(), String> {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/claimwatch");
    let baseline = load_source(&fixtures.join("arxiv-v1.json")).map_err(|e| e.to_string())?;
    let candidate = load_source(&fixtures.join("arxiv-v2.json")).map_err(|e| e.to_string())?;
    let prefix = fs::read_to_string(fixtures.join("arxiv-v2-comparison-prefix.txt"))
        .map_err(|e| e.to_string())?;
    let text = json!({
        "v1": {"planet": "K2-18 b", "quantity": "maximum hydrogen-helium mass fraction",
            "qualifier": "up_to", "multiplier": 5, "quote": baseline.excerpt},
        "v2": {"planet": "K2-18 b", "quantity": "maximum hydrogen-helium mass fraction",
            "quote": format!("{} {}", prefix.trim_end(), candidate.excerpt), "results": [
            {"qualifier": "about", "multiplier": 3, "temperature_k": 300, "pressure_bar": 1},
            {"qualifier": "about", "multiplier": 10, "temperature_k": 600, "pressure_bar": 1}
        ]}
    })
    .to_string();

    // Capture the exact prompt `check` builds, on a throwaway database.
    let scratch = env::temp_dir().join(format!("claimwatch-synthetic-{}", std::process::id()));
    fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;
    let draft = scratch.join("draft.md");
    fs::copy(fixtures.join("draft.md"), &draft).map_err(|e| e.to_string())?;
    let mut db = open_database(&scratch.join("s.sqlite3")).map_err(|e| e.to_string())?;
    save_pin(&mut db, CLAIM, &draft, 1, baseline).map_err(|e| e.to_string())?;
    let mut prompt = String::new();
    check_with(&mut db, CLAIM, candidate, |seen| {
        prompt = seen.to_owned();
        Ok(Generated {
            text: Some(text.clone()),
            elapsed: Duration::from_millis(1),
            request_id: None,
        })
    })
    .map_err(|e| e.to_string())?;
    drop(db);
    let _ = fs::remove_dir_all(&scratch);

    let recording = json!({
        "mode": "replay",
        "recorded_from": "synthetic test fixture",
        "model": "synthetic-fixture",
        "recorded_on": date,
        "elapsed_ms": 0,
        "request_id": "synthetic-1",
        "prompt_sha256": format!("{:x}", Sha256::digest(prompt.as_bytes())),
        "text": text,
    });
    fs::write(
        out_path,
        serde_json::to_string_pretty(&recording).expect("serializable") + "\n",
    )
    .map_err(|e| format!("Could not write {}: {e}", out_path.display()))
}
