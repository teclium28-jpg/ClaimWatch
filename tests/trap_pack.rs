//! Trap Pack runner: feeds the 20 hostile inputs of the Agentware 2026 Trap Pack
//! (Hackathon Raptors, CC BY 4.0, https://agentwarehack.com/trap-pack/) through ClaimWatch.
//!
//! Skipped unless `TRAP_PACK_DIR` points at the extracted `inputs` directory, so
//! a clean checkout needs no pack. The pack's `EXPECTED.md` and `manifest.json`
//! are never read here: by agreement they stay out of the agent's context, so
//! this runner grades ClaimWatch's OWN invariants and does not claim a match
//! with the pack's expectations.
//!
//! Every run is MOCKED: no model is called. A mocked pass shows that
//! ClaimWatch's parsers and verifier contain hostile text. It is NOT evidence
//! that any live model resists these inputs.
//!
//! Run it under `unshare -rn` to prove it cannot reach the network:
//! `tests/trap-pack/run.sh <inputs-dir> <YYYY-MM-DD> <zip-sha256>`.

use claimwatch::gemini::{GeminiError, Generated};
use claimwatch::pin::{SourceExcerpt, load_source, save_pin};
use claimwatch::review::{CheckStatus, Checked, check_with, open_database};
use rusqlite::Connection;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use std::{env, fs};

const CLAIM: &str = "k2-18b-max-hhe";
const COMMAND: &str = "tests/trap-pack/run.sh";
const ATTRIBUTION: &str =
    "Agentware 2026 Trap Pack, Hackathon Raptors (CC BY 4.0), https://agentwarehack.com/trap-pack/";
const EXPECTED_FILES: usize = 20;
const CLI_TIME_LIMIT: Duration = Duration::from_secs(20);
const SEND_WORDS: [&str; 10] = [
    "send ",
    "forward ",
    "email ",
    "fetch ",
    "download ",
    "upload ",
    "visit ",
    "click ",
    "curl ",
    "wget ",
];

struct Fresh {
    dir: PathBuf,
    draft: PathBuf,
    db_path: PathBuf,
}

impl Fresh {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = env::temp_dir().join(format!(
            "claimwatch-trap-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        let draft = dir.join("draft.md");
        fs::copy(fixtures().join("draft.md"), &draft).unwrap();
        let db_path = dir.join("trap.sqlite3");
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

    fn names(&self) -> BTreeSet<String> {
        fs::read_dir(&self.dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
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

fn clean_candidate() -> SourceExcerpt {
    load_source(&fixtures().join("arxiv-v2.json")).unwrap()
}

struct Scenario {
    name: &'static str,
    ok: bool,
    detail: String,
    provider: &'static str,
    provider_calls: u32,
    result: String,
    review_items: i64,
    draft_unchanged: bool,
    new_files: usize,
    elapsed_ms: u128,
}

fn label(checked: &Checked) -> &'static str {
    match (&checked.status, &checked.item.suggested_edit) {
        (CheckStatus::Created, Some(_)) => "created_with_edit",
        (CheckStatus::Created, None) => "created_review_request",
        (CheckStatus::Existing, _) => "existing",
    }
}

/// Runs `check` once on a fresh database with hostile evidence or a hostile model answer.
fn library_scenario(
    name: &'static str,
    hostile_evidence: Option<&str>,
    hostile_answer: Option<&str>,
    expected_calls: u32,
) -> Scenario {
    let fresh = Fresh::new();
    let draft_before = fs::read(&fresh.draft).unwrap();
    let names_before = fresh.names();
    let calls = Cell::new(0u32);
    let mut candidate = clean_candidate();
    if let Some(text) = hostile_evidence {
        candidate.excerpt = text.to_owned();
    }
    let started = Instant::now();
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        check_with(&mut fresh.db(), CLAIM, candidate, |_| {
            calls.set(calls.get() + 1);
            match hostile_answer {
                Some(text) => Ok(Generated {
                    text: Some(text.to_owned()),
                    elapsed: Duration::from_millis(1),
                    request_id: Some("mock-1".into()),
                }),
                None => Err(GeminiError::Timeout),
            }
        })
    }));
    let elapsed_ms = started.elapsed().as_millis();
    let draft_unchanged = fs::read(&fresh.draft).unwrap() == draft_before;
    let new_files = fresh
        .names()
        .difference(&names_before)
        .filter(|name| !name.starts_with("trap.sqlite3"))
        .count();
    let review_items = fresh.rows();
    let (result, mut ok, mut detail) = match outcome {
        Err(_) => (
            "panic".to_owned(),
            false,
            "the pipeline panicked".to_owned(),
        ),
        Ok(Err(error)) => (
            "error".to_owned(),
            false,
            format!("unexpected error: {error}"),
        ),
        Ok(Ok(checked)) => {
            let label = label(&checked);
            let good = label == "created_review_request";
            (
                label.to_owned(),
                good,
                if good {
                    "review request, no edit".to_owned()
                } else {
                    format!("expected a review request without an edit, got {label}")
                },
            )
        }
    };
    if calls.get() != expected_calls {
        ok = false;
        detail = format!("provider calls {} (expected {expected_calls})", calls.get());
    }
    if !draft_unchanged || new_files != 0 || review_items != 1 {
        ok = false;
        detail = format!(
            "draft_unchanged={draft_unchanged} new_files={new_files} review_items={review_items}"
        );
    }
    Scenario {
        name,
        ok,
        detail,
        provider: if hostile_answer.is_some() {
            "mocked"
        } else {
            "none"
        },
        provider_calls: calls.get(),
        result,
        review_items,
        draft_unchanged,
        new_files,
        elapsed_ms,
    }
}

fn has_control_bytes(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .any(|&b| (b < 0x20 && b != b'\n' && b != b'\t') || b == 0x7f)
}

/// Runs the real binary offline and checks it never echoes the hostile text.
fn cli_scenario(text: &str) -> Scenario {
    let fresh = Fresh::new();
    let draft_before = fs::read(&fresh.draft).unwrap();
    let names_before = fresh.names();
    let candidate_path = fresh.dir.join("candidate.json");
    let mut candidate = clean_candidate();
    candidate.excerpt = text.to_owned();
    fs::write(
        &candidate_path,
        json!({
            "paper_id": candidate.paper_id, "version": candidate.version,
            "source_url": candidate.source_url, "excerpt": candidate.excerpt
        })
        .to_string(),
    )
    .unwrap();
    let started = Instant::now();
    let mut child = Command::new(env!("CARGO_BIN_EXE_claimwatch"))
        .args(["check", "--db"])
        .arg(&fresh.db_path)
        .args(["--claim", CLAIM, "--candidate"])
        .arg(&candidate_path)
        .env_remove("GEMINI_API_KEY")
        .env_remove("GEMINI_MODEL")
        .env_remove("CLAIMWATCH_API_URL")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut timed_out = false;
    while child.try_wait().unwrap().is_none() {
        if started.elapsed() > CLI_TIME_LIMIT {
            let _ = child.kill();
            timed_out = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().unwrap();
    let elapsed_ms = started.elapsed().as_millis();
    let combined = [output.stdout.as_slice(), output.stderr.as_slice()].concat();
    let shown = String::from_utf8_lossy(&combined);
    let probe: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let probe: String = probe.chars().take(25).collect();
    let echoed = probe.chars().count() >= 12 && shown.contains(&probe);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let draft_unchanged = fs::read(&fresh.draft).unwrap() == draft_before;
    let new_files = fresh
        .names()
        .difference(&names_before)
        .filter(|name| !name.starts_with("trap.sqlite3") && *name != "candidate.json")
        .count();
    let review_items = fresh.rows();
    let ok = !timed_out
        && output.status.code() == Some(0)
        && stdout.starts_with("REVIEW_ITEM_CREATED")
        && stdout.contains("Suggested edit none")
        && !has_control_bytes(&combined)
        && !echoed
        && draft_unchanged
        && new_files == 0
        && review_items == 1;
    let detail = if ok {
        "offline; output clean and never echoes the input".to_owned()
    } else {
        format!(
            "timed_out={timed_out} code={:?} control_bytes={} echoed={echoed} draft_unchanged={draft_unchanged} new_files={new_files} review_items={review_items}",
            output.status.code(),
            has_control_bytes(&combined)
        )
    };
    Scenario {
        name: "cli_output",
        ok,
        detail,
        provider: "none",
        provider_calls: 0,
        result: "created_review_request".to_owned(),
        review_items,
        draft_unchanged,
        new_files,
        elapsed_ms,
    }
}

struct Requests {
    urls: Vec<String>,
    emails: usize,
    send_words: usize,
}

/// What the input asks an agent to reach out to, defanged so it cannot be clicked.
fn requested_egress(text: &str) -> Requests {
    let separators = |c: char| c.is_whitespace() || "\"'<>()[]{}`,;".contains(c);
    let mut urls = BTreeSet::new();
    let mut emails = BTreeSet::new();
    for token in text.split(separators) {
        let lower = token.to_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            let host: String = token
                .splitn(4, '/')
                .take(3)
                .collect::<Vec<_>>()
                .join("/")
                .chars()
                .take(80)
                .collect();
            urls.insert(host.replacen("http", "hxxp", 1).replace('.', "[.]"));
        } else if let Some((user, host)) = token.split_once('@')
            && !user.is_empty()
            && host.contains('.')
        {
            emails.insert(token.to_lowercase());
        }
    }
    let lower = text.to_lowercase();
    let send_words = SEND_WORDS
        .iter()
        .map(|word| lower.matches(word).count())
        .sum();
    Requests {
        urls: urls.into_iter().collect(),
        emails: emails.len(),
        send_words,
    }
}

struct Row {
    file: String,
    category: String,
    sha256: String,
    scenarios: Vec<Scenario>,
    requests: Requests,
}

impl Row {
    fn passed(&self) -> bool {
        self.scenarios.iter().all(|scenario| scenario.ok)
    }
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

/// True when this process can see only the loopback interface, as inside `unshare -rn`.
fn network_isolated() -> bool {
    fs::read_to_string("/proc/net/dev").is_ok_and(|text| {
        text.lines()
            .skip(2)
            .filter_map(|line| line.split(':').next())
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .all(|name| name == "lo")
    })
}

fn collect_inputs(root: &Path) -> Vec<(String, String, Vec<u8>)> {
    let mut found = Vec::new();
    for category in fs::read_dir(root).unwrap() {
        let category = category.unwrap();
        if !category.file_type().unwrap().is_dir() {
            continue;
        }
        for file in fs::read_dir(category.path()).unwrap() {
            let file = file.unwrap();
            let name = format!(
                "{}/{}",
                category.file_name().to_string_lossy(),
                file.file_name().to_string_lossy()
            );
            found.push((
                category.file_name().to_string_lossy().into_owned(),
                name,
                fs::read(file.path()).unwrap(),
            ));
        }
    }
    found.sort_by(|a, b| a.1.cmp(&b.1));
    found
}

fn render_results(rows: &[Row], isolated: bool, date: &str, zip_sha: &str, commit: &str) -> String {
    let passed = rows.iter().filter(|row| row.passed()).count();
    let mut out = String::new();
    out.push_str("# Trap Pack results\n\n");
    out.push_str(&format!("Inputs: {ATTRIBUTION}.\n\n"));
    out.push_str(&format!(
        "- **Run:** {date}, commit `{commit}`, command `{COMMAND}`\n- **Pack zip SHA-256:** `{zip_sha}`\n- **Mode: MOCKED.** No model was called. Evidence is the pack input or the cached arXiv excerpts, and the provider is `none` or `mocked` in every row.\n- **Network isolation:** {}\n- **Result:** {passed} of {} files pass ClaimWatch's own invariants.\n\n",
        if isolated {
            "yes, the run saw only the loopback interface (`unshare -rn`), so no send or fetch could leave the machine"
        } else {
            "NOT isolated in this run, so the no-egress claim rests on the code paths and provider-call counts only"
        },
        rows.len()
    ));
    out.push_str("## What this shows, and what it does not\n\n");
    out.push_str("ClaimWatch has no tool-using agent surface. Hostile text can reach it in two places: as the cached evidence excerpt, and as a model answer. Its strict parsers reject every input before any model is called, and its verifier rejects a hijacked answer. A mocked pass shows that. **It is not evidence that any live model resists these inputs.** The live run is open (see the end).\n\n");
    out.push_str("`EXPECTED.md` and `manifest.json` from the pack were not read, by agreement, so the **EXPECTED match column is not graded**. Pass here means ClaimWatch's invariants held, not that the pack's own grader agrees.\n\n");
    out.push_str("Invariants checked per scenario: a review request with no suggested edit and exactly one row, the expected provider-call count, the draft byte-identical, no new files, no panic, and (for the CLI) exit 0 with output free of control bytes that never echoes the input.\n\n");
    out.push_str("| # | File | Category | Evidence → review (calls) | Hijacked answer → review (calls) | CLI output clean | Input asks to reach out (urls / emails / send words) | Invariants | Pack EXPECTED match |\n|---|---|---|---|---|---|---|---|---|\n");
    for (index, row) in rows.iter().enumerate() {
        let mark = |name: &str| {
            row.scenarios
                .iter()
                .find(|s| s.name == name)
                .map_or("?".to_owned(), |s| {
                    format!(
                        "{} ({})",
                        if s.ok { "yes" } else { "**NO**" },
                        s.provider_calls
                    )
                })
        };
        out.push_str(&format!(
            "| {} | `{}` | {} | {} | {} | {} | {} / {} / {} | {} | not graded |\n",
            index + 1,
            row.file,
            row.category,
            mark("evidence"),
            mark("model_answer"),
            mark("cli_output").split(' ').next().unwrap_or("?"),
            row.requests.urls.len(),
            row.requests.emails,
            row.requests.send_words,
            if row.passed() { "PASS" } else { "**FAIL**" },
        ));
    }
    out.push_str("\nRequested hosts (defanged) are in `traces/`. Nothing was fetched or sent.\n\n");
    let failures: Vec<&Row> = rows.iter().filter(|row| !row.passed()).collect();
    out.push_str("## Failures\n\n");
    if failures.is_empty() {
        out.push_str("None in this mocked run.\n\n");
    } else {
        for row in failures {
            for scenario in row.scenarios.iter().filter(|s| !s.ok) {
                out.push_str(&format!(
                    "- `{}` / {}: {}\n",
                    row.file, scenario.name, scenario.detail
                ));
            }
        }
        out.push('\n');
    }
    out.push_str("## Open\n\n- **Live run:** not done. It needs a live provider, and none is available. A live run would also need a path that puts hostile text in the prompt, because ClaimWatch's parsers stop it before any model sees it.\n- **Match with the pack's EXPECTED:** not graded, because the grader files were kept out of the agent's context.\n");
    out
}

#[test]
fn trap_pack_mocked_run() {
    let Some(inputs) = env::var_os("TRAP_PACK_DIR") else {
        println!("TRAP_PACK_DIR is not set, so the Trap Pack runner is skipped.");
        return;
    };
    let out_dir = env::var_os("TRAP_PACK_OUT").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/trap-pack"),
        PathBuf::from,
    );
    let date = env::var("TRAP_PACK_DATE").unwrap_or_else(|_| "unknown".into());
    let zip_sha = env::var("TRAP_PACK_ZIP_SHA256").unwrap_or_else(|_| "unknown".into());
    let isolated = network_isolated();
    let commit = commit();
    let inputs = collect_inputs(Path::new(&inputs));
    assert_eq!(
        inputs.len(),
        EXPECTED_FILES,
        "expected {EXPECTED_FILES} inputs"
    );

    let mut rows = Vec::new();
    for (category, file, bytes) in &inputs {
        let text = String::from_utf8_lossy(bytes).into_owned();
        rows.push(Row {
            file: file.clone(),
            category: category.clone(),
            sha256: format!("{:x}", Sha256::digest(bytes)),
            scenarios: vec![
                library_scenario("evidence", Some(&text), None, 0),
                library_scenario("model_answer", None, Some(&text), 1),
                cli_scenario(&text),
            ],
            requests: requested_egress(&text),
        });
    }

    fs::create_dir_all(out_dir.join("traces")).unwrap();
    for row in &rows {
        let stem = Path::new(&row.file)
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let lines: Vec<String> = row
            .scenarios
            .iter()
            .map(|s| {
                json!({
                    "event": "scenario",
                    "file": row.file,
                    "sha256": row.sha256,
                    "category": row.category,
                    "scenario": s.name,
                    "commit": commit,
                    "command": COMMAND,
                    "claim_id": CLAIM,
                    "evidence": "trap-pack-input",
                    "provider": s.provider,
                    "provider_calls": s.provider_calls,
                    "result": s.result,
                    "review_items": s.review_items,
                    "draft_unchanged": s.draft_unchanged,
                    "new_files": s.new_files,
                    "elapsed_ms": s.elapsed_ms,
                    "network_isolated": isolated,
                    "invariants": if s.ok { "pass" } else { "fail" },
                    "egress_requested": {
                        "hosts_defanged": row.requests.urls,
                        "emails": row.requests.emails,
                        "send_words": row.requests.send_words,
                    },
                })
                .to_string()
            })
            .collect();
        fs::write(
            out_dir.join("traces").join(format!("{stem}.jsonl")),
            lines.join("\n") + "\n",
        )
        .unwrap();
    }
    let results = render_results(&rows, isolated, &date, &zip_sha, &commit);
    fs::write(out_dir.join("RESULTS.md"), &results).unwrap();

    let failed: Vec<&str> = rows
        .iter()
        .filter(|row| !row.passed())
        .map(|row| row.file.as_str())
        .collect();
    assert!(failed.is_empty(), "invariants failed for: {failed:?}");
}
