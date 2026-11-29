//! Makes ONE live comparison request through the hosted relay, runs `check`
//! with it, and saves the real response for later offline replay.
//!
//! Usage: record_live <seeded-db> <candidate-fixture.json> <out.json> <YYYY-MM-DD>
//! Needs CLAIMWATCH_API_URL. Never retries: a failure is reported once.

use claimwatch::gemini::{GeminiError, Generated};
use claimwatch::hosted;
use claimwatch::pin::load_source;
use claimwatch::review::{self, CheckStatus};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{env, fs, process::ExitCode, time::Duration};

const MAX_TEXT_BYTES: usize = 16 * 1024;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let [db_path, candidate_path, out_path, date] = args.as_slice() else {
        eprintln!("Usage: record_live <seeded-db> <candidate.json> <out.json> <YYYY-MM-DD>");
        return ExitCode::from(2);
    };
    let Some(url) = hosted::configured_url() else {
        eprintln!("Set CLAIMWATCH_API_URL to the relay's HTTPS base URL.");
        return ExitCode::from(2);
    };
    match record(db_path, candidate_path, out_path, date, &url) {
        Ok(summary) => {
            println!("{summary}");
            ExitCode::SUCCESS
        }
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::FAILURE
        }
    }
}

fn record(
    db_path: &str,
    candidate_path: &str,
    out_path: &str,
    date: &str,
    url: &str,
) -> Result<String, String> {
    let candidate = load_source(candidate_path.as_ref()).map_err(|error| error.to_string())?;
    let mut db = review::open_database(db_path.as_ref()).map_err(|error| error.to_string())?;
    let mut captured = None;
    let checked = review::check_with(&mut db, "k2-18b-max-hhe", candidate, |prompt| {
        let reply = hosted::request(url, "compare")?;
        captured = Some((
            format!("{:x}", Sha256::digest(prompt.as_bytes())),
            reply.model.clone(),
            reply.elapsed_ms,
            reply.request_id.clone(),
            reply.text.clone(),
        ));
        Ok::<Generated, GeminiError>(Generated {
            text: reply.text,
            elapsed: Duration::from_millis(reply.elapsed_ms),
            request_id: Some(reply.request_id),
        })
    })
    .map_err(|error| format!("LIVE_CHECK_FAILED {error}"))?;

    let (prompt_sha256, model, elapsed_ms, request_id, text) =
        captured.ok_or("The saved item already existed, so no live call was made.")?;
    let text = text.ok_or("The relay returned no answer text.")?;
    if text.len() > MAX_TEXT_BYTES || serde_json::from_str::<serde_json::Value>(&text).is_err() {
        return Err("The relay text is not the expected small JSON answer.".into());
    }
    let recording = json!({
        "mode": "replay",
        "recorded_from": "live relay",
        "model": model,
        "recorded_on": date,
        "elapsed_ms": elapsed_ms,
        "request_id": request_id,
        "prompt_sha256": prompt_sha256,
        "text": text,
    });
    fs::write(
        out_path,
        serde_json::to_string_pretty(&recording).expect("recording is serializable") + "\n",
    )
    .map_err(|error| format!("Could not write {out_path}: {error}"))?;
    let outcome = match (&checked.status, &checked.item.suggested_edit) {
        (CheckStatus::Created, Some(_)) => "created review item with a suggested edit",
        (CheckStatus::Created, None) => "created review request without an edit",
        (CheckStatus::Existing, _) => "item already existed",
    };
    Ok(format!(
        "LIVE_CHECK_OK {outcome}\nmodel={model} elapsed_ms={elapsed_ms} request_id={request_id}\nSaved {out_path}"
    ))
}
