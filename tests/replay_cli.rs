//! Drives the real `claimwatch check --replay` and `watch --replay` binaries.
//!
//! The Gemini variables and the relay URL are removed from every child, so
//! these runs are offline by construction. The recording here is a SYNTHETIC
//! TEST FIXTURE labelled as such. It is not a real model response, and these
//! tests prove ClaimWatch's replay plumbing, not any live model's behaviour.

use claimwatch::gemini::Generated;
use claimwatch::pin::{load_source, save_pin};
use claimwatch::review::{check_with, open_database};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use std::{fs, thread};

const CLAIM: &str = "k2-18b-max-hhe";

struct Scratch {
    dir: PathBuf,
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/claimwatch")
}

/// The scripted answer a recording would hold for the demo evidence.
fn answer_text() -> String {
    let baseline = load_source(&fixtures().join("arxiv-v1.json")).unwrap();
    let candidate = load_source(&fixtures().join("arxiv-v2.json")).unwrap();
    let prefix = fs::read_to_string(fixtures().join("arxiv-v2-comparison-prefix.txt")).unwrap();
    json!({
        "v1": {"planet": "K2-18 b", "quantity": "maximum hydrogen-helium mass fraction",
            "qualifier": "up_to", "multiplier": 5, "quote": baseline.excerpt},
        "v2": {"planet": "K2-18 b", "quantity": "maximum hydrogen-helium mass fraction",
            "quote": format!("{} {}", prefix.trim_end(), candidate.excerpt), "results": [
            {"qualifier": "about", "multiplier": 3, "temperature_k": 300, "pressure_bar": 1},
            {"qualifier": "about", "multiplier": 10, "temperature_k": 600, "pressure_bar": 1}
        ]}
    })
    .to_string()
}

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "claimwatch-replay-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        let draft = dir.join("draft.md");
        fs::copy(fixtures().join("draft.md"), &draft).unwrap();
        let mut db = open_database(&dir.join("c.sqlite3")).unwrap();
        let baseline = load_source(&fixtures().join("arxiv-v1.json")).unwrap();
        save_pin(&mut db, CLAIM, &draft, 1, baseline).unwrap();
        fs::copy(fixtures().join("arxiv-v2.json"), dir.join("v2.json")).unwrap();
        Self { dir }
    }

    fn path(&self, name: &str) -> String {
        self.dir.join(name).to_string_lossy().into_owned()
    }

    /// Captures the exact prompt `check` builds, using a throwaway database.
    fn exact_prompt(&self) -> String {
        let other = Scratch::new();
        let mut db = open_database(&other.dir.join("c.sqlite3")).unwrap();
        let candidate = load_source(&fixtures().join("arxiv-v2.json")).unwrap();
        let mut seen = String::new();
        check_with(&mut db, CLAIM, candidate, |prompt| {
            seen = prompt.to_owned();
            Ok(Generated {
                text: Some(answer_text()),
                elapsed: Duration::from_millis(1),
                request_id: None,
            })
        })
        .unwrap();
        seen
    }

    fn write_recording(&self, prompt: &str, recorded_from: &str) -> String {
        let recording = json!({
            "mode": "replay",
            "recorded_from": recorded_from,
            "model": "test-model",
            "recorded_on": "2026-11-30",
            "elapsed_ms": 1440,
            "request_id": "1700000000000-7",
            "prompt_sha256": format!("{:x}", Sha256::digest(prompt.as_bytes())),
            "text": answer_text(),
        });
        let path = self.path("recording.json");
        fs::write(&path, recording.to_string()).unwrap();
        path
    }

    fn offline(&self, subcommand: &str, extra: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_claimwatch"));
        command
            .args([
                subcommand,
                "--db",
                &self.path("c.sqlite3"),
                "--claim",
                CLAIM,
                "--candidate",
                &self.path("v2.json"),
            ])
            .args(extra)
            .env_remove("GEMINI_API_KEY")
            .env_remove("GEMINI_MODEL")
            .env_remove("CLAIMWATCH_API_URL")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn rows(&self) -> i64 {
        open_database(&self.dir.join("c.sqlite3"))
            .unwrap()
            .query_row("SELECT COUNT(*) FROM review_items", [], |row| row.get(0))
            .unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn a_replayed_check_is_offline_labelled_and_saves_one_verified_item() {
    let scratch = Scratch::new();
    let recording = scratch.write_recording(&scratch.exact_prompt(), "synthetic test fixture");
    let output = scratch
        .offline("check", &["--replay", &recording])
        .output()
        .unwrap();
    let stdout = text(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(stdout.starts_with("REVIEW_ITEM_CREATED"), "{stdout}");
    assert!(stdout.contains("Suggested edit Composition gradients can increase K2-18 b's"));
    assert!(stdout.contains("about 3× at 300 K and about 10× at 600 K, both at 1 bar"));
    assert!(stdout.contains("Request ID replay-1700000000000-7"));
    assert!(stdout.contains("Provider replay (recorded from synthetic test fixture on 2026-11-30"));
    assert!(stdout.contains("NOT a live model response"));
    assert_eq!(scratch.rows(), 1);

    // A second run reuses the saved item and still needs no network.
    let again = scratch
        .offline("check", &["--replay", &recording])
        .output()
        .unwrap();
    assert!(text(&again.stdout).starts_with("REVIEW_ITEM_EXISTS"));
    assert_eq!(scratch.rows(), 1);
}

#[test]
fn the_committed_synthetic_fixture_still_matches_the_current_prompt() {
    // If the comparison prompt ever changes, regenerate it with
    // `cargo run --example synthetic_replay -- fixtures/claimwatch/synthetic-replay.json <date>`.
    let scratch = Scratch::new();
    let fixture = fixtures().join("synthetic-replay.json");
    let output = scratch
        .offline("check", &["--replay", fixture.to_str().unwrap()])
        .output()
        .unwrap();
    let stdout = text(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(stdout.starts_with("REVIEW_ITEM_CREATED"), "{stdout}");
    assert!(stdout.contains("Suggested edit Composition gradients can increase K2-18 b's"));
    assert!(stdout.contains("recorded from synthetic test fixture"));
    assert!(stdout.contains("NOT a live model response"));
}

#[test]
fn six_simultaneous_processes_leave_exactly_one_row() {
    let scratch = Scratch::new();
    let recording = scratch.write_recording(&scratch.exact_prompt(), "synthetic test fixture");
    let children: Vec<_> = (0..6)
        .map(|_| {
            scratch
                .offline("check", &["--replay", &recording])
                .spawn()
                .unwrap()
        })
        .collect();
    let outputs: Vec<Output> = children
        .into_iter()
        .map(|child| child.wait_with_output().unwrap())
        .collect();
    for output in &outputs {
        assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    }
    let created = outputs
        .iter()
        .filter(|output| text(&output.stdout).starts_with("REVIEW_ITEM_CREATED"))
        .count();
    assert_eq!(created, 1, "exactly one process may create the item");
    assert_eq!(scratch.rows(), 1);
}

#[test]
fn a_recording_for_different_evidence_is_a_provider_failure_that_saves_nothing() {
    let scratch = Scratch::new();
    let recording = scratch.write_recording("some other prompt entirely", "synthetic test fixture");
    let output = scratch
        .offline("check", &["--replay", &recording])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert!(
        text(&output.stderr)
            .contains("PROVIDER_FAILURE The replay was recorded for different evidence.")
    );
    assert_eq!(scratch.rows(), 0);
}

#[test]
fn a_missing_or_invalid_recording_is_an_input_error() {
    let scratch = Scratch::new();
    let missing = scratch.path("nope.json");
    let output = scratch
        .offline("check", &["--replay", &missing])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let bad = scratch.path("bad.json");
    fs::write(&bad, r#"{"mode":"live"}"#).unwrap();
    let output = scratch
        .offline("check", &["--replay", &bad])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("Invalid replay recording"));
    assert_eq!(scratch.rows(), 0);
}

#[test]
fn a_replayed_watch_labels_every_trace_line_as_replay() {
    let scratch = Scratch::new();
    let recording = scratch.write_recording(&scratch.exact_prompt(), "synthetic test fixture");
    let trace = scratch.path("trace.jsonl");
    let output = scratch
        .offline(
            "watch",
            &[
                "--every",
                "1",
                "--max-runs",
                "3",
                "--trace",
                &trace,
                "--replay",
                &recording,
            ],
        )
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(
        text(&output.stdout).contains("WATCH_DONE reason=max_runs ticks=3 provider_failures=0")
    );
    thread::sleep(Duration::from_millis(10));
    let lines: Vec<Value> = fs::read_to_string(&trace)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 5);
    let results: Vec<&str> = lines[1..4]
        .iter()
        .map(|line| line["result"].as_str().unwrap())
        .collect();
    assert_eq!(results, ["created_with_edit", "existing", "existing"]);
    for line in &lines {
        assert_eq!(line["provider"]["mode"], "replay");
        assert_eq!(line["provider"]["route"], "file");
        assert_eq!(
            line["provider"]["detail"]["recorded_from"],
            "synthetic test fixture"
        );
        assert_eq!(line["evidence"], "cached");
    }
    assert_eq!(lines[1]["request_id"], "replay-1700000000000-7");
    assert_eq!(scratch.rows(), 1);
}
