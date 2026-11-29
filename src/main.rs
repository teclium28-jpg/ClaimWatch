use claimwatch::gemini::{GREETING, Gemini, SMOKE_GENERATION};
use claimwatch::hosted;
use claimwatch::pin::{SourceExcerpt, load_source};
use claimwatch::review::{self, CheckError, CheckStatus, Checked};
use rusqlite::Connection;
use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "Usage: claimwatch [--help | smoke | check --db <file> --claim <id> --candidate <file>]\n\nCommands:\n  smoke    Verify that Gemini returns a text response.\n  check    Compare a saved pin with a newer cached excerpt and save one review item.";

const EXIT_FAILURE: u8 = 1;
const EXIT_USAGE: u8 = 2;
const EXIT_PROVIDER: u8 = 3;

fn main() -> ExitCode {
    let args: Vec<String> = env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    if args.first().map(String::as_str) == Some("check") {
        return check_command(&args[1..]);
    }
    match run(args.into_iter(), smoke) {
        Ok(output) => {
            println!("{output}");
            ExitCode::SUCCESS
        }
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::FAILURE
        }
    }
}

fn run(
    mut args: impl Iterator<Item = String>,
    smoke: impl FnOnce() -> Result<String, String>,
) -> Result<String, String> {
    match (args.next().as_deref(), args.next()) {
        (Some("--help"), None) => Ok(HELP.into()),
        (Some("smoke"), None) => smoke(),
        _ => Err("Expected --help, smoke, or check. Run claimwatch --help for usage.".into()),
    }
}

fn smoke() -> Result<String, String> {
    if let Some(url) = hosted::configured_url() {
        let reply = hosted::request(&url, "smoke").map_err(|error| error.to_string())?;
        if reply.text.is_none() {
            return Err(format!(
                "Gemini returned no answer text. Request ID {}.",
                reply.request_id
            ));
        }
        return Ok(format!(
            "GEMINI_OK model={} elapsed_ms={} request_id={}",
            reply.model, reply.elapsed_ms, reply.request_id
        ));
    }
    let gemini = Gemini::from_env().map_err(|error| error.to_string())?;
    let generated = gemini
        .generate(GREETING, SMOKE_GENERATION)
        .map_err(|error| error.to_string())?;
    if generated.text.is_none() {
        return Err("Gemini returned no answer text.".into());
    }
    Ok(format!(
        "GEMINI_OK model={} elapsed_ms={}",
        gemini.model(),
        generated.elapsed.as_millis()
    ))
}

#[derive(Debug, PartialEq, Eq)]
struct CheckArgs {
    db: PathBuf,
    claim: String,
    candidate: PathBuf,
}

fn parse_check_args(args: &[String]) -> Result<CheckArgs, String> {
    let (mut db, mut claim, mut candidate) = (None, None, None);
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        let slot = match flag.as_str() {
            "--db" => &mut db,
            "--claim" => &mut claim,
            "--candidate" => &mut candidate,
            other => return Err(format!("Unknown check option {other:?}.")),
        };
        let value = rest
            .next()
            .ok_or_else(|| format!("{flag} needs a value."))?;
        if slot.replace(value.clone()).is_some() {
            return Err(format!("{flag} was given more than once."));
        }
    }
    match (db, claim, candidate) {
        (Some(db), Some(claim), Some(candidate)) => Ok(CheckArgs {
            db: db.into(),
            claim,
            candidate: candidate.into(),
        }),
        _ => Err("check needs --db, --claim, and --candidate.".into()),
    }
}

fn check_command(args: &[String]) -> ExitCode {
    let parsed = match parse_check_args(args) {
        Ok(parsed) => parsed,
        Err(reason) => {
            eprintln!("{reason}\n{HELP}");
            return ExitCode::from(EXIT_USAGE);
        }
    };
    match run_check(&parsed, review::check) {
        Ok(output) => {
            println!("{output}");
            ExitCode::SUCCESS
        }
        Err((reason, code)) => {
            eprintln!("{reason}");
            ExitCode::from(code)
        }
    }
}

fn run_check(
    args: &CheckArgs,
    check: impl FnOnce(&mut Connection, &str, SourceExcerpt) -> Result<Checked, CheckError>,
) -> Result<String, (String, u8)> {
    let failure = |reason: String| (reason, EXIT_FAILURE);
    let candidate = load_source(&args.candidate).map_err(|error| failure(error.to_string()))?;
    let mut db = review::open_database(&args.db).map_err(|error| failure(error.to_string()))?;
    check(&mut db, &args.claim, candidate)
        .map(|checked| format_checked(&checked))
        .map_err(|error| match error {
            CheckError::Provider(error) => (format!("PROVIDER_FAILURE {error}"), EXIT_PROVIDER),
            other => failure(other.to_string()),
        })
}

fn format_checked(checked: &Checked) -> String {
    let item = &checked.item;
    let headline = match checked.status {
        CheckStatus::Created => "REVIEW_ITEM_CREATED",
        CheckStatus::Existing => "REVIEW_ITEM_EXISTS",
    };
    let mut lines = vec![
        headline.to_owned(),
        format!("Claim {}", item.claim_id),
        format!(
            "Versions v{} -> v{}",
            item.baseline_version, item.candidate_version
        ),
        format!("State {}", item.state.as_str()),
        match &item.suggested_edit {
            Some(edit) => format!("Suggested edit {edit}"),
            None => "Suggested edit none (human review requested)".to_owned(),
        },
        format!("Reason {}", item.reason),
        format!(
            "Draft {} (line {})",
            item.draft_path.display(),
            item.draft_line
        ),
        format!("Baseline {}", item.baseline_url),
        format!("Candidate {}", item.candidate_url),
    ];
    if let Some(elapsed) = checked.elapsed {
        lines.push(format!("Gemini elapsed_ms={}", elapsed.as_millis()));
    }
    if let Some(id) = &checked.request_id {
        lines.push(format!("Request ID {id}"));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use claimwatch::gemini::GeminiError;
    use claimwatch::pin::PinError;
    use claimwatch::review::{ReviewItem, ReviewState};
    use std::time::Duration;

    fn strings(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| (*part).to_owned()).collect()
    }

    fn checked(status: CheckStatus, edit: Option<&str>, timed: bool) -> Checked {
        Checked {
            status,
            item: ReviewItem {
                claim_id: "k2-18b-max-hhe".into(),
                paper_id: "2609.04318".into(),
                sentence: "pinned".into(),
                draft_path: "draft.md".into(),
                draft_line: 1,
                baseline_version: 1,
                candidate_version: 2,
                baseline_url: "https://arxiv.org/abs/2609.04318v1".into(),
                baseline_quote: "old".into(),
                baseline_sha256: "hash".into(),
                candidate_url: "https://arxiv.org/abs/2609.04318v2".into(),
                candidate_quote: "new".into(),
                reason: "because".into(),
                suggested_edit: edit.map(str::to_owned),
                state: ReviewState::Open,
            },
            elapsed: timed.then(|| Duration::from_millis(42)),
            request_id: timed.then(|| "req-7".to_owned()),
        }
    }

    #[test]
    fn help_succeeds_without_reading_configuration_or_sending() {
        let output = run(["--help"].into_iter().map(str::to_owned), || {
            panic!("help must not run smoke")
        })
        .unwrap();
        assert!(output.contains("Usage: claimwatch"));
        assert!(output.contains("smoke"));
        assert!(output.contains("check --db"));
    }

    #[test]
    fn check_options_are_parsed_in_any_order() {
        let parsed = parse_check_args(&strings(&[
            "--candidate",
            "v2.json",
            "--db",
            "a.sqlite3",
            "--claim",
            "c1",
        ]))
        .unwrap();
        assert_eq!(
            parsed,
            CheckArgs {
                db: "a.sqlite3".into(),
                claim: "c1".into(),
                candidate: "v2.json".into(),
            }
        );
    }

    #[test]
    fn missing_repeated_unknown_and_valueless_options_are_usage_errors() {
        for bad in [
            strings(&["--db", "a", "--claim", "c"]),
            strings(&["--db", "a", "--db", "b", "--claim", "c", "--candidate", "f"]),
            strings(&["--db", "a", "--claim", "c", "--candidate", "f", "--force"]),
            strings(&["--db", "a", "--claim", "c", "--candidate"]),
            strings(&[]),
        ] {
            assert!(parse_check_args(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_created_item_prints_the_edit_evidence_and_timing() {
        let text = format_checked(&checked(CheckStatus::Created, Some("new sentence"), true));
        assert!(text.starts_with("REVIEW_ITEM_CREATED\n"));
        assert!(text.contains("Suggested edit new sentence"));
        assert!(text.contains("Versions v1 -> v2"));
        assert!(text.contains("Baseline https://arxiv.org/abs/2609.04318v1"));
        assert!(text.contains("Candidate https://arxiv.org/abs/2609.04318v2"));
        assert!(text.contains("Gemini elapsed_ms=42"));
        assert!(text.contains("Request ID req-7"));
    }

    #[test]
    fn a_review_request_says_there_is_no_edit_and_a_repeat_says_it_exists() {
        let none = format_checked(&checked(CheckStatus::Created, None, false));
        assert!(none.contains("Suggested edit none (human review requested)"));
        let again = format_checked(&checked(CheckStatus::Existing, Some("x"), false));
        assert!(again.starts_with("REVIEW_ITEM_EXISTS\n"));
        assert!(!again.contains("Gemini elapsed_ms"));
    }

    #[test]
    fn provider_failures_and_input_errors_use_different_exit_codes() {
        let dir = std::env::temp_dir().join(format!("claimwatch-main-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let candidate = dir.join("v2.json");
        std::fs::write(
            &candidate,
            r#"{"paper_id":"p","version":2,"source_url":"u","excerpt":"e"}"#,
        )
        .unwrap();
        let args = CheckArgs {
            db: dir.join("c.sqlite3"),
            claim: "c".into(),
            candidate,
        };
        let (reason, code) = run_check(&args, |_, _, _| {
            Err(CheckError::Provider(GeminiError::Timeout))
        })
        .unwrap_err();
        assert_eq!(code, EXIT_PROVIDER);
        assert!(reason.starts_with("PROVIDER_FAILURE "));
        let (reason, code) = run_check(&args, |_, _, _| {
            Err(CheckError::Pin(PinError::PinNotFound {
                claim_id: "c".into(),
            }))
        })
        .unwrap_err();
        assert_eq!(code, EXIT_FAILURE);
        assert!(!reason.starts_with("PROVIDER_FAILURE"));
        let missing = CheckArgs {
            candidate: dir.join("nope.json"),
            ..args
        };
        let (_, code) =
            run_check(&missing, |_, _, _| panic!("no candidate, no check")).unwrap_err();
        assert_eq!(code, EXIT_FAILURE);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
