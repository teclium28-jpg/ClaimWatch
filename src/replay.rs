//! Offline replay of one recorded model response.
//!
//! A recording is the saved text of a real response plus where and when it was
//! recorded. Replaying it needs no network and no key. A recording is pinned to
//! one exact prompt by its SHA-256, so it cannot answer different evidence.
//!
//! This module never creates a recording. `examples/record_live.rs` saves real
//! ones. Tests build recordings labelled `synthetic test fixture`, and every
//! trace says `replay` so a reader cannot mistake a replay for a live call.

use crate::gemini::{GeminiError, Generated};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fmt::{self, Display, Formatter};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const MAX_TEXT_BYTES: usize = 16 * 1024;
const MAX_LABEL_BYTES: usize = 60;
/// A recording made from a real provider says so with this prefix.
const LIVE_PREFIX: &str = "live";

#[derive(Debug)]
pub enum ReplayError {
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    Invalid(&'static str),
}

impl Display for ReplayError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read { path, source } => {
                write!(
                    f,
                    "Could not read the replay {} ({source}).",
                    path.display()
                )
            }
            Self::Invalid(reason) => write!(f, "Invalid replay recording: {reason}"),
        }
    }
}

impl std::error::Error for ReplayError {}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Recording {
    pub mode: String,
    pub recorded_from: String,
    pub model: String,
    pub recorded_on: String,
    pub elapsed_ms: u64,
    pub request_id: String,
    pub prompt_sha256: String,
    pub text: String,
}

/// Reads and validates a recording.
pub fn load(path: &Path) -> Result<Recording, ReplayError> {
    let raw = fs::read_to_string(path).map_err(|source| ReplayError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    let recording: Recording = serde_json::from_str(&raw)
        .map_err(|_| ReplayError::Invalid("not the expected JSON, or it has unknown fields."))?;
    recording.validate()?;
    Ok(recording)
}

impl Recording {
    fn validate(&self) -> Result<(), ReplayError> {
        let invalid = ReplayError::Invalid;
        if self.mode != "replay" {
            return Err(invalid("mode must be \"replay\"."));
        }
        if self.recorded_from.is_empty() || self.recorded_from.len() > MAX_LABEL_BYTES {
            return Err(invalid("recorded_from must be 1 to 60 characters."));
        }
        if !valid_date(&self.recorded_on) {
            return Err(invalid("recorded_on must be a YYYY-MM-DD date."));
        }
        let model_ok = !self.model.is_empty()
            && self.model.len() <= 120
            && self
                .model
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b));
        if !model_ok {
            return Err(invalid("model is empty or has unexpected characters."));
        }
        let id_ok = !self.request_id.is_empty()
            && self.request_id.len() <= 34
            && self
                .request_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-');
        if !id_ok {
            return Err(invalid("request_id has unexpected characters."));
        }
        let hash_ok = self.prompt_sha256.len() == 64
            && self.prompt_sha256.bytes().all(|b| b.is_ascii_hexdigit());
        if !hash_ok {
            return Err(invalid("prompt_sha256 must be 64 hex characters."));
        }
        if self.text.len() > MAX_TEXT_BYTES {
            return Err(invalid("text is larger than 16 KB."));
        }
        Ok(())
    }

    /// True when the recording says it came from a real provider call.
    pub fn is_live_recording(&self) -> bool {
        self.recorded_from.starts_with(LIVE_PREFIX)
    }

    /// The details a trace records so a replay is never mistaken for a live call.
    pub fn detail(&self) -> Value {
        json!({
            "recorded_from": self.recorded_from,
            "recorded_on": self.recorded_on,
            "model": self.model,
        })
    }

    /// A provider that returns the recorded text for the one prompt it was recorded for.
    pub fn provider(&self) -> impl Fn(&str) -> Result<Generated, GeminiError> + '_ {
        move |prompt: &str| {
            if format!("{:x}", Sha256::digest(prompt.as_bytes())) != self.prompt_sha256 {
                return Err(GeminiError::Setup(
                    "The replay was recorded for different evidence.",
                ));
            }
            Ok(Generated {
                text: Some(self.text.clone()),
                elapsed: Duration::from_millis(self.elapsed_ms),
                request_id: Some(format!("replay-{}", self.request_id)),
            })
        }
    }
}

/// A calendar check that needs no date library: `YYYY-MM-DD` with real month and day ranges.
fn valid_date(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    let [year, month, day] = parts.as_slice() else {
        return false;
    };
    let number = |part: &str, width: usize| {
        (part.len() == width && part.bytes().all(|b| b.is_ascii_digit()))
            .then(|| part.parse::<u32>().ok())
            .flatten()
    };
    match (number(year, 4), number(month, 2), number(day, 2)) {
        (Some(year), Some(month), Some(day)) => {
            let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
            let days = match month {
                1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
                4 | 6 | 9 | 11 => 30,
                2 if leap => 29,
                2 => 28,
                _ => return false,
            };
            (1..=days).contains(&day)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    const PROMPT: &str = "Source data: one exact prompt";

    fn sha(text: &str) -> String {
        format!("{:x}", Sha256::digest(text.as_bytes()))
    }

    fn recording_json() -> Value {
        json!({
            "mode": "replay",
            "recorded_from": "synthetic test fixture",
            "model": "test-model",
            "recorded_on": "2026-11-30",
            "elapsed_ms": 1234,
            "request_id": "1700000000000-7",
            "prompt_sha256": sha(PROMPT),
            "text": "{\"answer\":true}"
        })
    }

    fn write(value: &Value) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "claimwatch-replay-{}-{}.json",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&path, value.to_string()).unwrap();
        path
    }

    fn load_value(value: Value) -> Result<Recording, ReplayError> {
        let path = write(&value);
        let result = load(&path);
        fs::remove_file(path).unwrap();
        result
    }

    #[test]
    fn a_valid_recording_loads_with_every_field() {
        let recording = load_value(recording_json()).unwrap();
        assert_eq!(recording.recorded_from, "synthetic test fixture");
        assert_eq!(recording.model, "test-model");
        assert_eq!(recording.recorded_on, "2026-11-30");
        assert_eq!(recording.elapsed_ms, 1234);
        assert_eq!(recording.text, "{\"answer\":true}");
        assert!(!recording.is_live_recording());
    }

    #[test]
    fn only_a_recording_that_says_live_counts_as_a_live_recording() {
        for (from, live) in [
            ("live relay", true),
            ("live gemini", true),
            ("synthetic test fixture", false),
            ("handwritten", false),
        ] {
            let mut value = recording_json();
            value["recorded_from"] = json!(from);
            assert_eq!(
                load_value(value).unwrap().is_live_recording(),
                live,
                "{from}"
            );
        }
    }

    #[test]
    fn malformed_recordings_are_rejected_before_use() {
        let long_text = "x".repeat(MAX_TEXT_BYTES + 1);
        let long_label = "y".repeat(MAX_LABEL_BYTES + 1);
        let cases = [
            ("mode", json!("live")),
            ("recorded_on", json!("30/11/2026")),
            ("recorded_on", json!("2026-13-45")),
            ("recorded_on", json!("2026-02-30")),
            ("prompt_sha256", json!("abc")),
            ("request_id", json!("bad id!")),
            ("model", json!("")),
            ("recorded_from", json!("")),
            ("recorded_from", json!(long_label)),
            ("text", json!(long_text)),
        ];
        for (field, bad) in cases {
            let mut value = recording_json();
            value[field] = bad;
            assert!(load_value(value).is_err(), "{field} should be rejected");
        }
        let mut extra = recording_json();
        extra["api_key"] = json!("secret");
        assert!(load_value(extra).is_err(), "unknown fields are rejected");
        assert!(load(Path::new("/no/such/replay.json")).is_err());
    }

    #[test]
    fn leap_days_are_real_dates() {
        assert!(valid_date("2028-02-29"));
        assert!(!valid_date("2026-02-29"));
        assert!(!valid_date("2100-02-29"));
    }

    #[test]
    fn the_provider_replays_the_text_only_for_the_recorded_prompt() {
        let recording = load_value(recording_json()).unwrap();
        let replay = recording.provider();
        let generated = replay(PROMPT).unwrap();
        assert_eq!(generated.text.as_deref(), Some("{\"answer\":true}"));
        assert_eq!(generated.elapsed, Duration::from_millis(1234));
        assert_eq!(
            generated.request_id.as_deref(),
            Some("replay-1700000000000-7")
        );
        let error = replay("different evidence")
            .err()
            .expect("a different prompt must be refused");
        assert!(matches!(error, GeminiError::Setup(_)));
        assert!(
            !error.to_string().contains("answer"),
            "no recorded text in errors"
        );
    }

    #[test]
    fn the_trace_detail_names_the_source_date_and_model() {
        let recording = load_value(recording_json()).unwrap();
        let detail = recording.detail();
        assert_eq!(detail["recorded_from"], "synthetic test fixture");
        assert_eq!(detail["recorded_on"], "2026-11-30");
        assert_eq!(detail["model"], "test-model");
    }
}
