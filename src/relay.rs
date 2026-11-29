//! Route handling shared by the local `claimwatch-server` and the Vercel functions.
//!
//! Both hosts run the same fixed greeting or K2-18 b comparison prompt on the
//! server side and answer with the same [`WireReply`] JSON. Raw upstream errors
//! never leave this module: they are logged by category and mapped to a
//! [`Failure`] before they are sent to a client.

use crate::compare::generate_demo;
use crate::gemini::{GREETING, Gemini, Generation, SMOKE_GENERATION};
use crate::hosted::{Failure, WireReply};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Hosted smoke requests get more time than the local CLI smoke command.
pub const HOSTED_SMOKE: Generation = Generation {
    timeout: Duration::from_secs(30),
    ..SMOKE_GENERATION
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Smoke,
    Compare,
}

/// A ready-to-send HTTP status and JSON body.
#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Returns a server-generated identifier that the client accepts: at most 40
/// ASCII letters, digits, or hyphens.
pub fn request_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis());
    format!("{millis}-{}", COUNTER.fetch_add(1, Ordering::Relaxed))
}

/// Builds the reply for a request that failed before or during the Gemini call.
pub fn failure_reply(id: String, model: &str, elapsed_ms: u64, failure: Failure) -> Reply {
    wire_reply(
        failure.status(),
        WireReply {
            request_id: id,
            model: model.into(),
            elapsed_ms,
            text: None,
            error: Some(failure),
        },
    )
}

/// Reads `GEMINI_API_KEY` and `GEMINI_MODEL` from the environment and runs one
/// blocking Gemini request for the route.
pub fn execute_from_env(route: Route) -> Reply {
    let id = request_id();
    match Gemini::from_env() {
        Ok(gemini) => execute(&gemini, route, id),
        Err(error) => {
            eprintln!("request_id={id} route={route:?} upstream={error}");
            failure_reply(id, "", 0, Failure::from(&error))
        }
    }
}

/// Runs one blocking Gemini request for the route and logs its outcome.
pub fn execute(gemini: &Gemini, route: Route, id: String) -> Reply {
    let started = Instant::now();
    let result = match route {
        Route::Smoke => gemini.generate(GREETING, HOSTED_SMOKE),
        Route::Compare => generate_demo(gemini),
    };
    let model = gemini.model();
    match result {
        Ok(answer) => {
            let elapsed_ms = answer.elapsed.as_millis() as u64;
            eprintln!(
                "request_id={id} route={route:?} model={model} elapsed_ms={elapsed_ms} upstream=ok"
            );
            wire_reply(
                200,
                WireReply {
                    request_id: id,
                    model: model.into(),
                    elapsed_ms,
                    text: answer.text,
                    error: None,
                },
            )
        }
        Err(error) => {
            let elapsed_ms = started.elapsed().as_millis() as u64;
            eprintln!(
                "request_id={id} route={route:?} model={model} elapsed_ms={elapsed_ms} upstream={error}"
            );
            failure_reply(id, model, elapsed_ms, Failure::from(&error))
        }
    }
}

fn wire_reply(status: u16, reply: WireReply) -> Reply {
    Reply {
        status,
        body: serde_json::to_vec(&reply).expect("wire reply is serializable"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gemini::GeminiError;
    use serde_json::Value;

    #[test]
    fn request_ids_are_unique_and_match_the_client_rules() {
        let first = request_id();
        let second = request_id();
        assert_ne!(first, second);
        for id in [first, second] {
            assert!(id.len() <= 40);
            assert!(id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
        }
    }

    #[test]
    fn failure_replies_carry_the_status_and_hide_upstream_detail() {
        let cases = [
            (GeminiError::Timeout, 504, "timeout"),
            (GeminiError::Http(503), 503, "unavailable"),
            (GeminiError::Http(429), 429, "quota"),
            (GeminiError::Http(401), 502, "configuration"),
            (GeminiError::Missing("GEMINI_API_KEY"), 502, "configuration"),
            (GeminiError::MalformedReply, 502, "upstream"),
        ];
        for (error, status, label) in cases {
            let reply = failure_reply("id-1".into(), "m", 7, Failure::from(&error));
            assert_eq!(reply.status, status, "{error}");
            let body: Value = serde_json::from_slice(&reply.body).unwrap();
            assert_eq!(body["error"], label);
            assert_eq!(body["request_id"], "id-1");
            assert_eq!(body["text"], Value::Null);
            let text = String::from_utf8(reply.body).unwrap();
            assert!(!text.contains("GEMINI_API_KEY"));
        }
    }

    #[test]
    fn missing_configuration_is_a_sanitized_failure_without_a_gemini_call() {
        // Skipped when the variables exist, so a developer's key is never used.
        if std::env::var_os("GEMINI_API_KEY").is_some()
            || std::env::var_os("GEMINI_MODEL").is_some()
        {
            return;
        }
        let reply = execute_from_env(Route::Smoke);
        assert_eq!(reply.status, 502);
        let body: Value = serde_json::from_slice(&reply.body).unwrap();
        assert_eq!(body["error"], "configuration");
        assert_eq!(body["model"], "");
    }
}
