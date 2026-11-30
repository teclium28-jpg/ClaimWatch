use claimwatch::gemini::{GREETING, Gemini, SMOKE_GENERATION};
use claimwatch::hosted;
use claimwatch::pin::{SourceExcerpt, load_source};
use claimwatch::replay::{self, Recording};
use claimwatch::review::{self, CheckError, CheckStatus, Checked};
use claimwatch::watch::{
    ProviderInfo, StopReason, WatchConfig, WatchEnv, WatchSummary, watch as run_watch,
};
use rusqlite::Connection;
use std::collections::HashMap;
use std::env;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const HELP: &str = "Usage: claimwatch [--help | smoke | check ... | watch ...]\n\nCommands:\n  smoke    Verify that Gemini returns a text response.\n  check    Compare a saved pin with a newer cached excerpt and save one review item.\n           check --db <file> --claim <id> --candidate <file> [--replay <file>]\n  watch    Re-run check on a timer, with a hard run limit and a JSONL trace.\n           watch --db <file> --claim <id> --candidate <file> --every <secs> --max-runs <n> --trace <file> [--replay <file>]\n\n--replay answers from one recorded model response, offline, with no network and no key.";

const EXIT_FAILURE: u8 = 1;
const EXIT_USAGE: u8 = 2;
/// A provider failure for `check`, or a final tick that failed for `watch`.
const EXIT_PROVIDER: u8 = 3;
/// The conventional exit code for a process stopped by Ctrl+C.
const EXIT_INTERRUPTED: u8 = 130;
const SLEEP_SLICE: Duration = Duration::from_millis(200);

fn main() -> ExitCode {
    let args: Vec<String> = env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    match args.first().map(String::as_str) {
        Some("check") => return check_command(&args[1..]),
        Some("watch") => return watch_command(&args[1..]),
        _ => {}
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
        _ => {
            Err("Expected --help, smoke, check, or watch. Run claimwatch --help for usage.".into())
        }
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

/// Collects `--flag value` pairs. Unknown, repeated, or valueless flags are errors.
fn take_flags(
    args: &[String],
    allowed: &[&'static str],
) -> Result<HashMap<&'static str, String>, String> {
    let mut found = HashMap::new();
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        let name = allowed
            .iter()
            .find(|name| **name == flag.as_str())
            .ok_or_else(|| format!("Unknown option {flag:?}."))?;
        let value = rest
            .next()
            .ok_or_else(|| format!("{flag} needs a value."))?;
        if found.insert(*name, value.clone()).is_some() {
            return Err(format!("{flag} was given more than once."));
        }
    }
    Ok(found)
}

fn required(
    found: &mut HashMap<&'static str, String>,
    name: &'static str,
) -> Result<String, String> {
    found
        .remove(name)
        .ok_or_else(|| format!("{name} is required."))
}

#[derive(Debug, PartialEq, Eq)]
struct CheckArgs {
    db: PathBuf,
    claim: String,
    candidate: PathBuf,
    /// A recorded model response to answer from, instead of a live provider.
    replay: Option<PathBuf>,
}

const CHECK_FLAGS: [&str; 4] = ["--db", "--claim", "--candidate", "--replay"];

fn parse_check_args(args: &[String]) -> Result<CheckArgs, String> {
    let mut found = take_flags(args, &CHECK_FLAGS)?;
    Ok(CheckArgs {
        db: required(&mut found, "--db")?.into(),
        claim: required(&mut found, "--claim")?,
        candidate: required(&mut found, "--candidate")?.into(),
        replay: found.remove("--replay").map(PathBuf::from),
    })
}

fn load_replay(path: Option<&Path>) -> Result<Option<Recording>, String> {
    path.map(|path| replay::load(path).map_err(|error| error.to_string()))
        .transpose()
}

/// Says plainly that a replay is not a live call, and whether it was ever live.
fn replay_note(recording: &Recording) -> String {
    let kind = if recording.is_live_recording() {
        "a recorded live response"
    } else {
        "NOT a live model response"
    };
    format!(
        "Provider replay (recorded from {} on {}, model {}). This is {kind}.",
        recording.recorded_from, recording.recorded_on, recording.model
    )
}

fn check_command(args: &[String]) -> ExitCode {
    let parsed = match parse_check_args(args) {
        Ok(parsed) => parsed,
        Err(reason) => {
            eprintln!("{reason}\n{HELP}");
            return ExitCode::from(EXIT_USAGE);
        }
    };
    let recording = match load_replay(parsed.replay.as_deref()) {
        Ok(recording) => recording,
        Err(reason) => {
            eprintln!("{reason}");
            return ExitCode::from(EXIT_FAILURE);
        }
    };
    let result = match &recording {
        Some(recording) => run_check(&parsed, |db, claim, candidate| {
            review::check_with(db, claim, candidate, recording.provider())
        }),
        None => run_check(&parsed, review::check),
    };
    match result {
        Ok(output) => {
            println!("{output}");
            if let Some(recording) = &recording {
                println!("{}", replay_note(recording));
            }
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
        // A replay answers from a recording, so do not call this a Gemini time.
        lines.push(format!("Provider elapsed_ms={}", elapsed.as_millis()));
    }
    if let Some(id) = &checked.request_id {
        lines.push(format!("Request ID {id}"));
    }
    lines.join("\n")
}

#[derive(Debug, PartialEq, Eq)]
struct WatchArgs {
    check: CheckArgs,
    every: Duration,
    max_runs: u32,
    trace: PathBuf,
}

const WATCH_FLAGS: [&str; 7] = [
    "--db",
    "--claim",
    "--candidate",
    "--every",
    "--max-runs",
    "--trace",
    "--replay",
];

fn parse_watch_args(args: &[String]) -> Result<WatchArgs, String> {
    let mut found = take_flags(args, &WATCH_FLAGS)?;
    let every = required(&mut found, "--every")?
        .parse::<u64>()
        .map_err(|_| "--every must be a whole number of seconds.".to_owned())?;
    let max_runs = required(&mut found, "--max-runs")?
        .parse::<u32>()
        .map_err(|_| "--max-runs must be a whole number.".to_owned())?;
    Ok(WatchArgs {
        check: CheckArgs {
            db: required(&mut found, "--db")?.into(),
            claim: required(&mut found, "--claim")?,
            candidate: required(&mut found, "--candidate")?.into(),
            replay: found.remove("--replay").map(PathBuf::from),
        },
        every: Duration::from_secs(every),
        max_runs,
        trace: required(&mut found, "--trace")?.into(),
    })
}

/// The real world for `watch`: the system clock, an interruptible sleep, and
/// the live provider (the hosted relay or local Gemini variables).
struct LiveEnv {
    stop: Arc<AtomicBool>,
    /// When set, every tick answers from this recording and never touches the network.
    replay: Option<Recording>,
}

impl WatchEnv for LiveEnv {
    fn check(
        &mut self,
        db: &mut Connection,
        claim_id: &str,
        candidate: SourceExcerpt,
    ) -> Result<Checked, CheckError> {
        match &self.replay {
            Some(recording) => review::check_with(db, claim_id, candidate, recording.provider()),
            None => review::check(db, claim_id, candidate),
        }
    }

    fn now(&mut self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs())
    }

    fn sleep(&mut self, interval: Duration) -> bool {
        let started = Instant::now();
        while started.elapsed() < interval {
            if self.interrupted() {
                return false;
            }
            std::thread::sleep(SLEEP_SLICE.min(interval.saturating_sub(started.elapsed())));
        }
        !self.interrupted()
    }

    fn interrupted(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
}

fn watch_command(args: &[String]) -> ExitCode {
    let parsed = match parse_watch_args(args) {
        Ok(parsed) => parsed,
        Err(reason) => {
            eprintln!("{reason}\n{HELP}");
            return ExitCode::from(EXIT_USAGE);
        }
    };
    let config = match WatchConfig::new(parsed.check.claim.clone(), parsed.every, parsed.max_runs) {
        Ok(config) => config,
        Err(reason) => {
            eprintln!("{reason}");
            return ExitCode::from(EXIT_USAGE);
        }
    };
    match start_watch(&parsed, &config) {
        Ok(summary) => {
            println!("{}", format_summary(&summary, &parsed.trace));
            ExitCode::from(exit_code_for(&summary))
        }
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::from(EXIT_FAILURE)
        }
    }
}

fn start_watch(args: &WatchArgs, config: &WatchConfig) -> Result<WatchSummary, String> {
    let candidate = load_source(&args.check.candidate).map_err(|error| error.to_string())?;
    let mut db = review::open_database(&args.check.db).map_err(|error| error.to_string())?;
    let mut trace = open_trace(&args.trace)?;
    let stop = Arc::new(AtomicBool::new(false));
    let handler_flag = Arc::clone(&stop);
    ctrlc::set_handler(move || handler_flag.store(true, Ordering::SeqCst))
        .map_err(|error| format!("Could not install the Ctrl+C handler ({error})."))?;
    let replay = load_replay(args.check.replay.as_deref())?;
    let provider = match &replay {
        Some(recording) => ProviderInfo {
            mode: "replay",
            route: "file",
            detail: Some(recording.detail()),
        },
        None => ProviderInfo {
            mode: "live",
            route: if hosted::configured_url().is_some() {
                "relay"
            } else {
                "direct"
            },
            detail: None,
        },
    };
    run_watch(
        &mut db,
        config,
        &candidate,
        &provider,
        &mut LiveEnv { stop, replay },
        &mut trace,
    )
    .map_err(|error| format!("Could not write the trace ({error})."))
}

/// Appends to the trace so repeated runs keep one history.
fn open_trace(path: &Path) -> Result<fs::File, String> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)
            .map_err(|error| format!("Could not create {} ({error}).", parent.display()))?;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|error| format!("Could not open the trace {} ({error}).", path.display()))
}

fn exit_code_for(summary: &WatchSummary) -> u8 {
    match summary.stop {
        StopReason::Interrupted => EXIT_INTERRUPTED,
        StopReason::InputError => EXIT_FAILURE,
        StopReason::MaxRuns if summary.last_tick_failed => EXIT_PROVIDER,
        StopReason::MaxRuns => 0,
    }
}

fn format_summary(summary: &WatchSummary, trace: &Path) -> String {
    let mut lines = vec![format!(
        "WATCH_DONE reason={} ticks={} provider_failures={}",
        summary.stop.as_str(),
        summary.ticks,
        summary.provider_failures
    )];
    lines.push(match &summary.last_success {
        Some(last) => {
            let mut text = format!(
                "Last successful check tick={} result={}",
                last.tick, last.result
            );
            if let Some(ms) = last.elapsed_ms {
                text.push_str(&format!(" provider_elapsed_ms={ms}"));
            }
            if let Some(id) = &last.request_id {
                text.push_str(&format!(" request_id={id}"));
            }
            text
        }
        None => "Last successful check none".to_owned(),
    });
    lines.push(format!("Trace {}", trace.display()));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use claimwatch::gemini::GeminiError;
    use claimwatch::pin::PinError;
    use claimwatch::review::{ReviewItem, ReviewState};
    use claimwatch::watch::LastSuccess;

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

    fn summary(stop: StopReason, last_tick_failed: bool) -> WatchSummary {
        WatchSummary {
            ticks: 3,
            provider_failures: 1,
            last_tick_failed,
            last_success: Some(LastSuccess {
                tick: 2,
                at: 99,
                result: "created_with_edit",
                request_id: Some("req-9".into()),
                elapsed_ms: Some(1440),
            }),
            stop,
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
        assert!(output.contains("--max-runs"));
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
                replay: None,
            }
        );
    }

    #[test]
    fn an_optional_replay_file_is_accepted_by_check_and_watch() {
        let check = parse_check_args(&strings(&[
            "--db",
            "a",
            "--claim",
            "c",
            "--candidate",
            "f",
            "--replay",
            "r.json",
        ]))
        .unwrap();
        assert_eq!(check.replay, Some(PathBuf::from("r.json")));
        let watch = parse_watch_args(&strings(&[
            "--db",
            "a",
            "--claim",
            "c",
            "--candidate",
            "f",
            "--every",
            "5",
            "--max-runs",
            "2",
            "--trace",
            "t",
            "--replay",
            "r.json",
        ]))
        .unwrap();
        assert_eq!(watch.check.replay, Some(PathBuf::from("r.json")));
        assert!(
            parse_check_args(&strings(&[
                "--db",
                "a",
                "--claim",
                "c",
                "--candidate",
                "f",
                "--replay",
                "x",
                "--replay",
                "y",
            ]))
            .is_err()
        );
    }

    #[test]
    fn a_replay_note_says_when_it_is_not_a_live_response() {
        let mut recording = claimwatch::replay::load(&{
            let path = std::env::temp_dir().join(format!("cw-note-{}.json", std::process::id()));
            std::fs::write(
                &path,
                r#"{"mode":"replay","recorded_from":"synthetic test fixture","model":"m","recorded_on":"2026-11-30","elapsed_ms":1,"request_id":"a-1","prompt_sha256":"0000000000000000000000000000000000000000000000000000000000000000","text":"{}"}"#,
            )
            .unwrap();
            path
        })
        .unwrap();
        assert!(replay_note(&recording).contains("NOT a live model response"));
        recording.recorded_from = "live relay".into();
        assert!(replay_note(&recording).contains("a recorded live response"));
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
    fn watch_options_require_every_max_runs_and_a_trace_path() {
        let all = [
            "--db",
            "a.sqlite3",
            "--claim",
            "c1",
            "--candidate",
            "v2.json",
            "--every",
            "30",
            "--max-runs",
            "5",
            "--trace",
            "t.jsonl",
        ];
        let parsed = parse_watch_args(&strings(&all)).unwrap();
        assert_eq!(parsed.every, Duration::from_secs(30));
        assert_eq!(parsed.max_runs, 5);
        assert_eq!(parsed.trace, PathBuf::from("t.jsonl"));
        // Every flag is required, so a watch can never run without a hard limit.
        for skip in 0..all.len() / 2 {
            let mut partial = strings(&all);
            partial.drain(skip * 2..skip * 2 + 2);
            assert!(parse_watch_args(&partial).is_err(), "{partial:?}");
        }
        for (flag, bad) in [
            ("--every", "soon"),
            ("--max-runs", "-1"),
            ("--max-runs", "many"),
        ] {
            let mut args = strings(&all);
            let at = args.iter().position(|arg| arg == flag).unwrap();
            args[at + 1] = bad.to_owned();
            assert!(parse_watch_args(&args).is_err(), "{flag} {bad}");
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
        assert!(text.contains("Provider elapsed_ms=42"));
        assert!(text.contains("Request ID req-7"));
    }

    #[test]
    fn a_review_request_says_there_is_no_edit_and_a_repeat_says_it_exists() {
        let none = format_checked(&checked(CheckStatus::Created, None, false));
        assert!(none.contains("Suggested edit none (human review requested)"));
        let again = format_checked(&checked(CheckStatus::Existing, Some("x"), false));
        assert!(again.starts_with("REVIEW_ITEM_EXISTS\n"));
        assert!(!again.contains("elapsed_ms"));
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
            replay: None,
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

    #[test]
    fn watch_exit_codes_tell_a_clean_run_a_failed_tick_and_an_interrupt_apart() {
        assert_eq!(exit_code_for(&summary(StopReason::MaxRuns, false)), 0);
        assert_eq!(
            exit_code_for(&summary(StopReason::MaxRuns, true)),
            EXIT_PROVIDER
        );
        assert_eq!(
            exit_code_for(&summary(StopReason::Interrupted, false)),
            EXIT_INTERRUPTED
        );
        assert_eq!(
            exit_code_for(&summary(StopReason::InputError, true)),
            EXIT_FAILURE
        );
    }

    #[test]
    fn the_watch_summary_names_the_last_successful_check_or_says_none() {
        let text = format_summary(&summary(StopReason::MaxRuns, false), Path::new("t.jsonl"));
        assert!(text.starts_with("WATCH_DONE reason=max_runs ticks=3 provider_failures=1"));
        assert!(text.contains("Last successful check tick=2 result=created_with_edit"));
        assert!(text.contains("provider_elapsed_ms=1440 request_id=req-9"));
        assert!(text.contains("Trace t.jsonl"));
        let mut none = summary(StopReason::Interrupted, true);
        none.last_success = None;
        assert!(format_summary(&none, Path::new("t.jsonl")).contains("Last successful check none"));
    }
}
