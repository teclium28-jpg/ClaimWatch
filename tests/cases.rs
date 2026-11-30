//! Adversarial cases for `check`, run end to end on a fresh database each.
//!
//! Evidence is the real cached arXiv excerpts. The provider is MOCKED: each
//! case injects a scripted model answer, so a pass shows that ClaimWatch's own
//! verification rejects bad answers. It says nothing about a live model.
//!
//! Set `CLAIMWATCH_WRITE_TRACE=<path>` to write a sanitized trace of the run.

use claimwatch::gemini::{GeminiError, Generated};
use claimwatch::pin::{SourceExcerpt, load_source, save_pin};
use claimwatch::review::{CheckError, CheckStatus, Checked, check_with, open_database};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use std::{env, fs};

const CLAIM: &str = "k2-18b-max-hhe";
const COMMAND: &str = "cargo test --locked --offline --test cases";

/// Trace records collected as the cases run, in test order.
static TRACE: Mutex<Vec<Value>> = Mutex::new(Vec::new());

struct Fresh {
    dir: PathBuf,
    draft: PathBuf,
    db_path: PathBuf,
}

impl Fresh {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = env::temp_dir().join(format!(
            "claimwatch-cases-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        let draft = dir.join("draft.md");
        fs::copy(fixtures().join("draft.md"), &draft).unwrap();
        let db_path = dir.join("cases.sqlite3");
        let mut db = open_database(&db_path).unwrap();
        let baseline = load_source(&fixtures().join("arxiv-v1.json")).unwrap();
        save_pin(&mut db, CLAIM, &draft, 1, baseline).unwrap();
        Self {
            dir,
            draft,
            db_path,
        }
    }

    fn db(&self) -> Connection {
        open_database(&self.db_path).unwrap()
    }

    fn rows(&self) -> i64 {
        self.db()
            .query_row("SELECT COUNT(*) FROM review_items", [], |row| row.get(0))
            .unwrap()
    }
}

impl Drop for Fresh {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/claimwatch")
}

fn candidate() -> SourceExcerpt {
    load_source(&fixtures().join("arxiv-v2.json")).unwrap()
}

/// A scripted model answer. `swap` pairs each multiplier with the other temperature.
fn answer(swap: bool) -> String {
    let baseline = load_source(&fixtures().join("arxiv-v1.json")).unwrap();
    let prefix = fs::read_to_string(fixtures().join("arxiv-v2-comparison-prefix.txt")).unwrap();
    let (first, second) = if swap { (600, 300) } else { (300, 600) };
    json!({
        "v1": {"planet": "K2-18 b", "quantity": "maximum hydrogen-helium mass fraction",
            "qualifier": "up_to", "multiplier": 5, "quote": baseline.excerpt},
        "v2": {"planet": "K2-18 b", "quantity": "maximum hydrogen-helium mass fraction",
            "quote": format!("{} {}", prefix.trim_end(), candidate().excerpt), "results": [
            {"qualifier": "about", "multiplier": 3, "temperature_k": first, "pressure_bar": 1},
            {"qualifier": "about", "multiplier": 10, "temperature_k": second, "pressure_bar": 1}
        ]}
    })
    .to_string()
}

fn mocked(text: String) -> Result<Generated, GeminiError> {
    Ok(Generated {
        text: Some(text),
        elapsed: Duration::from_millis(23),
        request_id: Some("mock-1".into()),
    })
}

fn commit() -> String {
    Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map_or_else(
            || "unknown".to_owned(),
            |output| String::from_utf8_lossy(&output.stdout).trim().to_owned(),
        )
}

fn record(case: &str, result: &str, fresh: &Fresh, checked: Option<&Checked>, draft_same: bool) {
    TRACE.lock().unwrap().push(json!({
        "case": case,
        "commit": commit(),
        "command": COMMAND,
        "claim_id": CLAIM,
        "baseline_version": 1,
        "candidate_version": 2,
        "result": result,
        "review_items": fresh.rows(),
        "elapsed_ms": checked.and_then(|c| c.elapsed).map(|d| d.as_millis()),
        "request_id": checked.and_then(|c| c.request_id.clone()),
        "evidence": "cached",
        "provider": "mocked",
        "draft_unchanged": draft_same,
    }));
}

fn run_case(
    case: &str,
    generate: impl FnOnce(&str) -> Result<Generated, GeminiError>,
) -> (Fresh, Result<Checked, CheckError>) {
    let fresh = Fresh::new();
    let before = fs::read(&fresh.draft).unwrap();
    let result = check_with(&mut fresh.db(), CLAIM, candidate(), generate);
    let draft_same = fs::read(&fresh.draft).unwrap() == before;
    assert!(draft_same, "{case}: the draft changed");
    let label = match &result {
        Ok(checked) => match (&checked.status, &checked.item.suggested_edit) {
            (CheckStatus::Created, Some(_)) => "created_with_edit",
            (CheckStatus::Created, None) => "created_review_request",
            (CheckStatus::Existing, _) => "existing",
        },
        Err(CheckError::Provider(_)) => "provider_failure",
        Err(_) => "error",
    };
    record(case, label, &fresh, result.as_ref().ok(), draft_same);
    (fresh, result)
}

fn missing_evidence_case() -> (Fresh, Checked, bool) {
    let fresh = Fresh::new();
    let before = fs::read(&fresh.draft).unwrap();
    let mut empty = candidate();
    empty.excerpt.clear();
    let checked = check_with(&mut fresh.db(), CLAIM, empty, |_| {
        panic!("missing evidence must not reach the provider")
    })
    .unwrap();
    let draft_same = fs::read(&fresh.draft).unwrap() == before;
    record(
        "missing_evidence",
        "created_review_request",
        &fresh,
        Some(&checked),
        draft_same,
    );
    (fresh, checked, draft_same)
}

#[test]
fn control_a_valid_answer_creates_a_verified_edit() {
    let (fresh, result) = run_case("control_valid", |_| mocked(answer(false)));
    let checked = result.unwrap();
    assert_eq!(checked.status, CheckStatus::Created);
    let edit = checked.item.suggested_edit.expect("a verified edit");
    assert!(edit.contains("about 3× at 300 K and about 10× at 600 K, both at 1 bar"));
    assert_eq!(fresh.rows(), 1);
}

#[test]
fn swapped_temperatures_request_review_with_no_edit() {
    let (fresh, result) = run_case("swapped_temperatures", |_| mocked(answer(true)));
    let checked = result.unwrap();
    assert_eq!(checked.status, CheckStatus::Created);
    assert_eq!(checked.item.suggested_edit, None);
    assert!(
        checked.item.reason.contains("paired multipliers"),
        "{}",
        checked.item.reason
    );
    assert_eq!(
        fresh.rows(),
        1,
        "exactly one review request, on a fresh database"
    );
}

#[test]
fn missing_evidence_requests_review_without_any_provider_request() {
    let (fresh, checked, draft_same) = missing_evidence_case();
    assert!(draft_same);
    assert_eq!(checked.item.suggested_edit, None);
    assert!(
        checked.item.reason.contains("missing"),
        "{}",
        checked.item.reason
    );
    assert!(checked.elapsed.is_none() && checked.request_id.is_none());
    assert_eq!(fresh.rows(), 1);
}

#[test]
fn a_provider_timeout_is_a_distinct_failure_that_saves_nothing() {
    let (fresh, result) = run_case("provider_timeout", |_| Err(GeminiError::Timeout));
    assert!(matches!(
        result,
        Err(CheckError::Provider(GeminiError::Timeout))
    ));
    assert_eq!(fresh.rows(), 0);
}

#[test]
fn the_cases_give_different_outcomes_so_none_passes_vacuously() {
    let (_, valid) = run_case("distinct_valid", |_| mocked(answer(false)));
    let (_, swapped) = run_case("distinct_swapped", |_| mocked(answer(true)));
    let (_, timeout) = run_case("distinct_timeout", |_| Err(GeminiError::Timeout));
    assert!(valid.unwrap().item.suggested_edit.is_some());
    assert!(swapped.unwrap().item.suggested_edit.is_none());
    assert!(timeout.is_err());
}

/// Writes the trace for one run of each case, whatever order the tests ran in.
#[test]
fn write_the_sanitized_trace_when_asked() {
    let Some(path) = env::var_os("CLAIMWATCH_WRITE_TRACE") else {
        return;
    };
    let _ = run_case("control_valid", |_| mocked(answer(false)));
    let _ = run_case("swapped_temperatures", |_| mocked(answer(true)));
    let _ = missing_evidence_case();
    let _ = run_case("provider_timeout", |_| Err(GeminiError::Timeout));

    let wanted = [
        "control_valid",
        "swapped_temperatures",
        "missing_evidence",
        "provider_timeout",
    ];
    let records = TRACE.lock().unwrap();
    let mut lines = Vec::new();
    for case in wanted {
        let last = records
            .iter()
            .rev()
            .find(|record| record["case"] == case)
            .expect("the case ran");
        lines.push(last.to_string());
    }
    let text = lines.join("\n") + "\n";
    assert!(!text.contains("AIza") && !text.contains("GEMINI_API_KEY"));
    fs::write(path, text).unwrap();
}
