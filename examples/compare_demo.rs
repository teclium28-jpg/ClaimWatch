use claimwatch::compare::{Outcome, compare};
use claimwatch::pin::{PinError, load_evidence_pair, load_source};
use rusqlite::{Connection, OpenFlags};
use std::{env, error::Error, path::Path, process::ExitCode};

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let (Some(path), None) = (args.next(), args.next()) else {
        eprintln!("Usage: compare_demo <path-to-existing-demo-db>");
        return ExitCode::FAILURE;
    };
    match run(Path::new(&path)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Comparison failed. {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(path: &Path) -> Result<(), Box<dyn Error>> {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join("claimwatch");
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let pair = load_source(&fixtures.join("arxiv-v2.json"))
        .and_then(|candidate| load_evidence_pair(&db, "k2-18b-max-hhe", candidate));
    let pair = match pair {
        Ok(pair) => pair,
        Err(PinError::Database(error)) => return Err(error.into()),
        Err(error) => {
            print_review(&error.to_string());
            return Ok(());
        }
    };
    drop(db);

    let comparison = compare(&pair)?;
    match comparison.outcome {
        Outcome::ProposedEdit { sentence, reason } => {
            println!("PROPOSED_EDIT\n{sentence}\nReason {reason}");
        }
        Outcome::NeedsReview { reason } => print_review(reason),
    }
    println!("Baseline {}", comparison.baseline_url);
    println!("Candidate {}", comparison.candidate_url);
    if let Some(elapsed) = comparison.elapsed {
        println!("Gemini elapsed_ms={}", elapsed.as_millis());
    }
    if let Some(id) = comparison.request_id {
        println!("Request ID {id}");
    }
    Ok(())
}

fn print_review(reason: &str) {
    println!("NEEDS_REVIEW\nReason {reason}");
}
