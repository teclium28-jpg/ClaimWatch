//! Drives the real `claimwatch watch` binary.
//!
//! The Gemini variables and the relay URL are removed from the child's
//! environment, so every tick is a genuine provider failure that never reaches
//! the network. That is exactly the case `watch` must log and survive.

use claimwatch::pin::{load_source, save_pin};
use claimwatch::review::open_database;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::{Child, Output};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(unix)]
use std::thread;
#[cfg(unix)]
use std::time::{Duration, Instant};

const CLAIM: &str = "k2-18b-max-hhe";

struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "claimwatch-watch-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/claimwatch");
        let draft = dir.join("draft.md");
        fs::copy(fixtures.join("draft.md"), &draft).unwrap();
        let mut db = open_database(&dir.join("c.sqlite3")).unwrap();
        let baseline = load_source(&fixtures.join("arxiv-v1.json")).unwrap();
        save_pin(&mut db, CLAIM, &draft, 1, baseline).unwrap();
        fs::copy(fixtures.join("arxiv-v2.json"), dir.join("v2.json")).unwrap();
        Self { dir }
    }

    fn path(&self, name: &str) -> String {
        self.dir.join(name).to_string_lossy().into_owned()
    }

    fn command(&self, extra: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_claimwatch"));
        command
            .args([
                "watch",
                "--db",
                &self.path("c.sqlite3"),
                "--claim",
                CLAIM,
                "--candidate",
                &self.path("v2.json"),
                "--trace",
                &self.path("trace.jsonl"),
            ])
            .args(extra)
            .env_remove("GEMINI_API_KEY")
            .env_remove("GEMINI_MODEL")
            .env_remove("CLAIMWATCH_API_URL")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn trace(&self) -> Vec<Value> {
        fs::read_to_string(self.path("trace.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).expect("every trace line is JSON"))
            .collect()
    }

    fn review_rows(&self) -> i64 {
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

#[cfg(unix)]
fn finish(mut child: Child, limit: Duration) -> Output {
    let started = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if started.elapsed() > limit {
            let _ = child.kill();
            panic!("the watch process did not exit within {limit:?}");
        }
        thread::sleep(Duration::from_millis(50));
    }
    child.wait_with_output().unwrap()
}

#[test]
fn provider_failures_are_logged_and_every_tick_still_runs() {
    let scratch = Scratch::new();
    let output = scratch
        .command(&["--every", "1", "--max-runs", "3"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3), "{}", text(&output.stderr));
    let stdout = text(&output.stdout);
    assert!(
        stdout.contains("WATCH_DONE reason=max_runs ticks=3 provider_failures=3"),
        "{stdout}"
    );
    assert!(stdout.contains("Last successful check none"));

    let lines = scratch.trace();
    assert_eq!(lines.len(), 5, "start, three ticks, stop");
    assert_eq!(lines[0]["event"], "start");
    assert_eq!(lines[0]["max_runs"], 3);
    for tick in &lines[1..4] {
        assert_eq!(tick["event"], "tick");
        assert_eq!(tick["result"], "provider_failure");
        assert_eq!(tick["provider"]["mode"], "live");
        assert_eq!(tick["provider"]["route"], "direct");
        assert_eq!(tick["evidence"], "cached");
        assert_eq!(tick["last_success_tick"], Value::Null);
        assert!(!tick.to_string().contains("AIza"));
    }
    assert_eq!(lines[4]["event"], "stop");
    assert_eq!(lines[4]["reason"], "max_runs");
    assert_eq!(lines[4]["last_success"], Value::Null);
    assert_eq!(scratch.review_rows(), 0, "a provider failure saves nothing");
}

#[cfg(unix)]
#[test]
fn ctrl_c_stops_cleanly_between_ticks_and_finishes_the_trace() {
    let scratch = Scratch::new();
    let child = scratch
        .command(&["--every", "30", "--max-runs", "50"])
        .spawn()
        .unwrap();
    // Wait for the start record and the first tick, then interrupt during the sleep.
    let started = Instant::now();
    while scratch.trace().len() < 2 {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "no tick was traced"
        );
        thread::sleep(Duration::from_millis(50));
    }
    let signalled = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(signalled.success());
    let output = finish(child, Duration::from_secs(10));
    assert_eq!(output.status.code(), Some(130), "{}", text(&output.stderr));
    assert!(text(&output.stdout).contains("WATCH_DONE reason=interrupted ticks=1"));
    let lines = scratch.trace();
    let stop = lines.last().unwrap();
    assert_eq!(stop["event"], "stop");
    assert_eq!(stop["reason"], "interrupted");
    assert_eq!(stop["ticks"], 1);
}

#[test]
fn a_watch_without_a_max_runs_limit_is_refused() {
    let scratch = Scratch::new();
    let output = scratch.command(&["--every", "5"]).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(text(&output.stderr).contains("--max-runs is required"));
    assert!(scratch.trace().is_empty(), "nothing may run or be traced");
}

#[test]
fn a_max_runs_above_the_hard_limit_or_a_zero_interval_is_refused() {
    let scratch = Scratch::new();
    for extra in [
        ["--every", "5", "--max-runs", "1001"],
        ["--every", "5", "--max-runs", "0"],
        ["--every", "0", "--max-runs", "3"],
    ] {
        let output = scratch.command(&extra).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{extra:?}");
    }
    assert!(scratch.trace().is_empty());
}
