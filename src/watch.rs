//! Re-runs `check` on a timer and writes a JSONL trace.
//!
//! The loop always has a hard `max_runs`. A provider failure is logged and the
//! next tick still runs. A saved review item answers later ticks without a
//! provider request, so a long watch costs one request per version pair. An
//! interrupt finishes the current tick, writes a final record, and stops.

use crate::pin::SourceExcerpt;
use crate::review::{CheckError, CheckStatus, Checked};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::fmt::{self, Display, Formatter};
use std::io::{self, Write};
use std::time::Duration;

/// No watch may ask for more ticks than this.
pub const MAX_RUNS_CAP: u32 = 1000;
/// Ticks are at least this far apart.
pub const MIN_EVERY: Duration = Duration::from_secs(1);

#[derive(Debug, PartialEq, Eq)]
pub enum WatchConfigError {
    MaxRunsZero,
    MaxRunsTooLarge(u32),
    EveryTooShort,
}

impl Display for WatchConfigError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::MaxRunsZero => f.write_str("--max-runs must be at least 1."),
            Self::MaxRunsTooLarge(value) => write!(
                f,
                "--max-runs {value} is above the hard limit of {MAX_RUNS_CAP}."
            ),
            Self::EveryTooShort => write!(
                f,
                "--every must be at least {} second(s).",
                MIN_EVERY.as_secs()
            ),
        }
    }
}

impl std::error::Error for WatchConfigError {}

#[derive(Debug)]
pub struct WatchConfig {
    pub claim_id: String,
    pub every: Duration,
    pub max_runs: u32,
}

impl WatchConfig {
    pub fn new(
        claim_id: impl Into<String>,
        every: Duration,
        max_runs: u32,
    ) -> Result<Self, WatchConfigError> {
        if max_runs == 0 {
            return Err(WatchConfigError::MaxRunsZero);
        }
        if max_runs > MAX_RUNS_CAP {
            return Err(WatchConfigError::MaxRunsTooLarge(max_runs));
        }
        if every < MIN_EVERY {
            return Err(WatchConfigError::EveryTooShort);
        }
        Ok(Self {
            claim_id: claim_id.into(),
            every,
            max_runs,
        })
    }
}

/// Labels written into every trace so a reader can tell live from mocked runs.
#[derive(Clone, Debug)]
pub struct ProviderInfo {
    /// `live`, `mocked`, or `replay`.
    pub mode: &'static str,
    /// `relay`, `direct`, `file`, or `none`.
    pub route: &'static str,
    /// Extra labels, such as where and when a replayed response was recorded.
    pub detail: Option<Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    MaxRuns,
    Interrupted,
    InputError,
}

impl StopReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MaxRuns => "max_runs",
            Self::Interrupted => "interrupted",
            Self::InputError => "input_error",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastSuccess {
    pub tick: u32,
    pub at: u64,
    pub result: &'static str,
    pub request_id: Option<String>,
    pub elapsed_ms: Option<u128>,
}

#[derive(Debug)]
pub struct WatchSummary {
    pub ticks: u32,
    pub provider_failures: u32,
    pub last_tick_failed: bool,
    pub last_success: Option<LastSuccess>,
    pub stop: StopReason,
}

/// Everything the loop needs from the outside world, so tests need no clock,
/// no sleeping, and no network.
pub trait WatchEnv {
    fn check(
        &mut self,
        db: &mut Connection,
        claim_id: &str,
        candidate: SourceExcerpt,
    ) -> Result<Checked, CheckError>;
    /// Seconds since the Unix epoch.
    fn now(&mut self) -> u64;
    /// Waits for the interval. Returns `false` when interrupted.
    fn sleep(&mut self, interval: Duration) -> bool;
    fn interrupted(&self) -> bool;
}

/// Runs up to `config.max_runs` ticks and writes the trace. Returns early only
/// on an interrupt or an input error that retrying cannot fix.
pub fn watch<E: WatchEnv, W: Write>(
    db: &mut Connection,
    config: &WatchConfig,
    candidate: &SourceExcerpt,
    provider: &ProviderInfo,
    env: &mut E,
    trace: &mut W,
) -> io::Result<WatchSummary> {
    let mut provider_labels = json!({"mode": provider.mode, "route": provider.route});
    if let Some(detail) = &provider.detail {
        provider_labels["detail"] = detail.clone();
    }
    let record = |event: &str, at: u64| {
        json!({
            "event": event,
            "at": at,
            "claim_id": config.claim_id,
            "provider": provider_labels,
            "evidence": "cached",
        })
    };
    let mut start = record("start", env.now());
    start["every_secs"] = json!(config.every.as_secs());
    start["max_runs"] = json!(config.max_runs);
    start["candidate_version"] = json!(candidate.version);
    emit(trace, &start)?;

    let mut summary = WatchSummary {
        ticks: 0,
        provider_failures: 0,
        last_tick_failed: false,
        last_success: None,
        stop: StopReason::MaxRuns,
    };
    for tick in 1..=config.max_runs {
        if env.interrupted() {
            summary.stop = StopReason::Interrupted;
            break;
        }
        let outcome = env.check(db, &config.claim_id, candidate.clone());
        let at = env.now();
        summary.ticks = tick;
        let mut line = record("tick", at);
        line["tick"] = json!(tick);
        line["candidate_version"] = json!(candidate.version);
        let mut input_error = false;
        match outcome {
            Ok(checked) => {
                let result = result_label(&checked);
                summary.last_tick_failed = false;
                line["result"] = json!(result);
                line["baseline_version"] = json!(checked.item.baseline_version);
                line["provider_elapsed_ms"] = json!(checked.elapsed.map(|d| d.as_millis()));
                line["request_id"] = json!(checked.request_id);
                summary.last_success = Some(LastSuccess {
                    tick,
                    at,
                    result,
                    request_id: checked.request_id,
                    elapsed_ms: checked.elapsed.map(|elapsed| elapsed.as_millis()),
                });
            }
            Err(error) => {
                summary.last_tick_failed = true;
                let label = match &error {
                    CheckError::Provider(_) => {
                        summary.provider_failures += 1;
                        "provider_failure"
                    }
                    CheckError::Database(_) => "database_error",
                    CheckError::Pin(_) => {
                        input_error = true;
                        "input_error"
                    }
                };
                line["result"] = json!(label);
                line["error"] = json!(error.to_string());
            }
        }
        line["review_items"] = json!(count_items(db, &config.claim_id));
        line["last_success_tick"] = json!(summary.last_success.as_ref().map(|last| last.tick));
        emit(trace, &line)?;
        if input_error {
            // Retrying cannot fix a missing pin or an unusable candidate.
            summary.stop = StopReason::InputError;
            break;
        }
        if tick == config.max_runs {
            break;
        }
        if !env.sleep(config.every) {
            summary.stop = StopReason::Interrupted;
            break;
        }
    }

    let mut stop = record("stop", env.now());
    stop["reason"] = json!(summary.stop.as_str());
    stop["ticks"] = json!(summary.ticks);
    stop["provider_failures"] = json!(summary.provider_failures);
    stop["last_success"] = summary.last_success.as_ref().map_or(Value::Null, |last| {
        json!({
            "tick": last.tick,
            "at": last.at,
            "result": last.result,
            "request_id": last.request_id,
            "elapsed_ms": last.elapsed_ms,
        })
    });
    emit(trace, &stop)?;
    Ok(summary)
}

fn result_label(checked: &Checked) -> &'static str {
    match (&checked.status, &checked.item.suggested_edit) {
        (CheckStatus::Created, Some(_)) => "created_with_edit",
        (CheckStatus::Created, None) => "created_review_request",
        (CheckStatus::Existing, _) => "existing",
    }
}

fn count_items(db: &Connection, claim_id: &str) -> Option<i64> {
    db.query_row(
        "SELECT COUNT(*) FROM review_items WHERE claim_id = ?1",
        [claim_id],
        |row| row.get(0),
    )
    .ok()
}

/// Writes one line and flushes, so a reader or an interrupt never sees half a trace.
fn emit<W: Write>(trace: &mut W, value: &Value) -> io::Result<()> {
    writeln!(trace, "{value}")?;
    trace.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gemini::GeminiError;
    use crate::review::check_with;
    use crate::review::tests::{Workspace, candidate, good_answer, reply, rows};
    use serde_json::Value;
    use std::cell::Cell;
    use std::collections::VecDeque;
    use std::fs;

    const CLAIM: &str = "k2-18b-max-hhe";
    const LIVE_RELAY: ProviderInfo = ProviderInfo {
        mode: "live",
        route: "relay",
        detail: None,
    };

    struct FakeEnv {
        answers: VecDeque<Result<String, GeminiError>>,
        provider_calls: u32,
        clock: u64,
        sleeps: Vec<Duration>,
        /// Interrupt once this many sleeps have happened.
        interrupt_after_sleeps: Option<usize>,
        interrupted_now: Cell<bool>,
    }

    impl FakeEnv {
        fn new(answers: Vec<Result<String, GeminiError>>) -> Self {
            Self {
                answers: answers.into(),
                provider_calls: 0,
                clock: 1_000,
                sleeps: Vec::new(),
                interrupt_after_sleeps: None,
                interrupted_now: Cell::new(false),
            }
        }
    }

    impl WatchEnv for FakeEnv {
        fn check(
            &mut self,
            db: &mut Connection,
            claim_id: &str,
            candidate: SourceExcerpt,
        ) -> Result<Checked, CheckError> {
            check_with(db, claim_id, candidate, |_| {
                self.provider_calls += 1;
                match self
                    .answers
                    .pop_front()
                    .expect("a scripted provider answer")
                {
                    Ok(text) => reply(&text),
                    Err(error) => Err(error),
                }
            })
        }

        fn now(&mut self) -> u64 {
            self.clock += 10;
            self.clock
        }

        fn sleep(&mut self, interval: Duration) -> bool {
            self.sleeps.push(interval);
            if self.interrupt_after_sleeps == Some(self.sleeps.len()) {
                self.interrupted_now.set(true);
                return false;
            }
            true
        }

        fn interrupted(&self) -> bool {
            self.interrupted_now.get()
        }
    }

    fn config(max_runs: u32) -> WatchConfig {
        WatchConfig::new(CLAIM, Duration::from_secs(30), max_runs).unwrap()
    }

    fn run(
        space: &Workspace,
        config: &WatchConfig,
        env: &mut FakeEnv,
    ) -> (WatchSummary, Vec<Value>) {
        let mut db = space.db();
        let mut trace = Vec::new();
        let summary = watch(&mut db, config, &candidate(), &LIVE_RELAY, env, &mut trace).unwrap();
        let lines = String::from_utf8(trace)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).expect("every trace line is JSON"))
            .collect();
        (summary, lines)
    }

    fn results(lines: &[Value]) -> Vec<String> {
        lines
            .iter()
            .filter(|line| line["event"] == "tick")
            .map(|line| line["result"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn config_requires_a_hard_max_runs_and_a_sane_interval() {
        let every = Duration::from_secs(30);
        assert_eq!(
            WatchConfig::new(CLAIM, every, 0).unwrap_err(),
            WatchConfigError::MaxRunsZero
        );
        assert_eq!(
            WatchConfig::new(CLAIM, every, MAX_RUNS_CAP + 1).unwrap_err(),
            WatchConfigError::MaxRunsTooLarge(MAX_RUNS_CAP + 1)
        );
        assert_eq!(
            WatchConfig::new(CLAIM, Duration::from_millis(999), 3).unwrap_err(),
            WatchConfigError::EveryTooShort
        );
        assert!(WatchConfig::new(CLAIM, MIN_EVERY, MAX_RUNS_CAP).is_ok());
    }

    #[test]
    fn it_runs_exactly_max_runs_ticks_and_later_ticks_cost_no_request() {
        let space = Workspace::new();
        let mut env = FakeEnv::new(vec![Ok(good_answer())]);
        let (summary, lines) = run(&space, &config(3), &mut env);
        assert_eq!(summary.ticks, 3);
        assert_eq!(summary.stop, StopReason::MaxRuns);
        assert_eq!(env.provider_calls, 1);
        assert_eq!(env.sleeps, vec![Duration::from_secs(30); 2]);
        assert_eq!(
            results(&lines),
            ["created_with_edit", "existing", "existing"]
        );
        assert_eq!(lines.len(), 5, "start, three ticks, stop");
        assert_eq!(lines[0]["event"], "start");
        assert_eq!(lines[4]["event"], "stop");
        assert_eq!(lines[4]["reason"], "max_runs");
        assert_eq!(rows(&space.db()), 1);
    }

    #[test]
    fn provider_failures_are_logged_and_the_next_tick_still_runs() {
        let space = Workspace::new();
        let mut env = FakeEnv::new(vec![
            Err(GeminiError::Timeout),
            Err(GeminiError::Http(503)),
            Ok(good_answer()),
        ]);
        let (summary, lines) = run(&space, &config(4), &mut env);
        assert_eq!(
            results(&lines),
            [
                "provider_failure",
                "provider_failure",
                "created_with_edit",
                "existing"
            ]
        );
        let ticks: Vec<&Value> = lines.iter().filter(|l| l["event"] == "tick").collect();
        assert!(ticks[0]["error"].as_str().unwrap().contains("timed out"));
        assert!(ticks[1]["error"].as_str().unwrap().contains("503"));
        assert_eq!(ticks[0]["last_success_tick"], Value::Null);
        assert_eq!(ticks[2]["last_success_tick"], 3);
        assert_eq!(ticks[3]["last_success_tick"], 4);
        assert_eq!(summary.provider_failures, 2);
        assert!(!summary.last_tick_failed);
        assert_eq!(summary.last_success.as_ref().unwrap().tick, 4);
        assert_eq!(env.provider_calls, 3);
        assert_eq!(rows(&space.db()), 1);
    }

    #[test]
    fn a_run_of_only_failures_has_no_last_success() {
        let space = Workspace::new();
        let mut env = FakeEnv::new(vec![Err(GeminiError::Timeout), Err(GeminiError::Timeout)]);
        let (summary, lines) = run(&space, &config(2), &mut env);
        assert!(summary.last_success.is_none());
        assert!(summary.last_tick_failed);
        assert_eq!(summary.provider_failures, 2);
        assert_eq!(lines.last().unwrap()["last_success"], Value::Null);
        assert_eq!(rows(&space.db()), 0);
    }

    #[test]
    fn a_successful_check_is_recorded_with_its_request_and_timing() {
        let space = Workspace::new();
        let mut env = FakeEnv::new(vec![Ok(good_answer())]);
        let (summary, lines) = run(&space, &config(1), &mut env);
        let last = summary.last_success.unwrap();
        assert_eq!(last.tick, 1);
        assert_eq!(last.result, "created_with_edit");
        assert_eq!(last.request_id.as_deref(), Some("test-1"));
        assert_eq!(last.elapsed_ms, Some(23));
        let stop = lines.last().unwrap();
        assert_eq!(stop["last_success"]["tick"], 1);
        assert_eq!(stop["last_success"]["request_id"], "test-1");
        assert_eq!(stop["last_success"]["elapsed_ms"], 23);
    }

    #[test]
    fn an_interrupt_finishes_the_trace_and_stops_early() {
        let space = Workspace::new();
        let mut env = FakeEnv::new(vec![Ok(good_answer())]);
        env.interrupt_after_sleeps = Some(1);
        let (summary, lines) = run(&space, &config(5), &mut env);
        assert_eq!(summary.ticks, 1);
        assert_eq!(summary.stop, StopReason::Interrupted);
        let stop = lines.last().unwrap();
        assert_eq!(stop["event"], "stop");
        assert_eq!(stop["reason"], "interrupted");
        assert_eq!(stop["ticks"], 1);
    }

    #[test]
    fn an_interrupt_before_the_first_tick_makes_no_request() {
        let space = Workspace::new();
        let mut env = FakeEnv::new(vec![]);
        env.interrupted_now.set(true);
        let (summary, lines) = run(&space, &config(5), &mut env);
        assert_eq!(summary.ticks, 0);
        assert_eq!(summary.stop, StopReason::Interrupted);
        assert_eq!(env.provider_calls, 0);
        assert_eq!(lines.len(), 2, "start and stop only");
    }

    #[test]
    fn an_unknown_claim_stops_with_an_input_error_instead_of_retrying() {
        let space = Workspace::new();
        let mut env = FakeEnv::new(vec![]);
        let bad = WatchConfig::new("no-such-claim", Duration::from_secs(30), 5).unwrap();
        let (summary, lines) = run(&space, &bad, &mut env);
        assert_eq!(summary.ticks, 1);
        assert_eq!(summary.stop, StopReason::InputError);
        assert_eq!(results(&lines), ["input_error"]);
        assert!(env.sleeps.is_empty());
        assert_eq!(env.provider_calls, 0);
    }

    #[test]
    fn trace_lines_carry_labels_and_never_secrets() {
        let space = Workspace::new();
        let mut env = FakeEnv::new(vec![Err(GeminiError::Timeout), Ok(good_answer())]);
        let (_, lines) = run(&space, &config(2), &mut env);
        for line in &lines {
            assert_eq!(line["provider"]["mode"], "live");
            assert_eq!(line["provider"]["route"], "relay");
            assert_eq!(line["evidence"], "cached");
            assert_eq!(line["claim_id"], CLAIM);
            let text = line.to_string();
            assert!(!text.contains("AIza") && !text.contains("GEMINI_API_KEY"));
        }
        let tick = &lines[1];
        for key in ["tick", "at", "candidate_version", "result", "review_items"] {
            assert!(tick.get(key).is_some(), "tick record is missing {key}");
        }
        assert_eq!(tick["tick"], 1);
        assert_eq!(tick["review_items"], 0);
        assert_eq!(lines[2]["review_items"], 1);
    }

    #[test]
    fn a_replay_detail_is_recorded_on_every_trace_line() {
        let space = Workspace::new();
        let mut env = FakeEnv::new(vec![Ok(good_answer())]);
        let replay = ProviderInfo {
            mode: "replay",
            route: "file",
            detail: Some(json!({"recorded_from": "synthetic test fixture"})),
        };
        let mut db = space.db();
        let mut trace = Vec::new();
        watch(
            &mut db,
            &config(2),
            &candidate(),
            &replay,
            &mut env,
            &mut trace,
        )
        .unwrap();
        let lines: Vec<Value> = String::from_utf8(trace)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert!(lines.len() >= 3);
        for line in &lines {
            assert_eq!(line["provider"]["mode"], "replay");
            assert_eq!(line["provider"]["route"], "file");
            assert_eq!(
                line["provider"]["detail"]["recorded_from"],
                "synthetic test fixture"
            );
        }
    }

    #[test]
    fn watching_never_changes_the_draft() {
        let space = Workspace::new();
        let before = fs::read(&space.draft).unwrap();
        let mut env = FakeEnv::new(vec![Err(GeminiError::Timeout), Ok(good_answer())]);
        run(&space, &config(4), &mut env);
        assert_eq!(fs::read(&space.draft).unwrap(), before);
    }
}
