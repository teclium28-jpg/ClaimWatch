use claimwatch::pin::{
    EvidencePair, PinError, load_evidence_pair, load_source, open_database, save_pin,
};
use std::env;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let (Some(path), None) = (args.next(), args.next()) else {
        eprintln!("Usage: pin_demo <path-to-demo-db>");
        return ExitCode::FAILURE;
    };
    match show_pin(Path::new(&path)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn show_pin(db_path: &Path) -> Result<(), PinError> {
    let claim_id = "k2-18b-max-hhe";
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join("claimwatch");
    let baseline = load_source(&fixtures.join("arxiv-v1.json"))?;
    let candidate = load_source(&fixtures.join("arxiv-v2.json"))?;
    {
        let mut db = open_database(db_path)?;
        save_pin(&mut db, claim_id, &fixtures.join("draft.md"), 1, baseline)?;
    }
    let reopened = open_database(db_path)?;
    let EvidencePair { pin, candidate } = load_evidence_pair(&reopened, claim_id, candidate)?;

    println!("Claim {}", pin.claim_id);
    println!(
        "Draft {} (line {})",
        pin.draft_path.display(),
        pin.draft_line
    );
    println!("Sentence {}", pin.sentence);
    println!(
        "Baseline v{}  {}",
        pin.baseline.version, pin.baseline.source_url
    );
    println!("{}", pin.baseline.excerpt);
    println!("Baseline SHA-256 {}", pin.baseline_sha256);
    println!("Candidate v{}  {}", candidate.version, candidate.source_url);
    println!("{}", candidate.excerpt);
    Ok(())
}
