//! One REAL fetch of version 2 of arXiv paper 2609.04318, through the same
//! fetcher `check --fetch` uses.
//!
//! It makes a single real request to export.arxiv.org, so it only runs when
//! `CLAIMWATCH_LIVE_ARXIV=1` is set. By default it skips itself, so a normal
//! `cargo test` needs no network. The model is still a scripted stand-in, so
//! this proves the live EVIDENCE path, not any model's behaviour.

use claimwatch::compare::locate_candidate_excerpt;
use claimwatch::evidence::{EvidenceSource, FetchOutcome, Resolved, resolve};
use claimwatch::fetch::{Fetcher, HttpTransport, SystemClock};
use claimwatch::gemini::Generated;
use claimwatch::pin::{load_source, save_pin};
use claimwatch::review::{CheckStatus, check_resolved, open_database};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs};

const CLAIM: &str = "k2-18b-max-hhe";

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/claimwatch")
}

#[test]
fn a_real_v2_fetch_passes_the_strict_evidence_path() {
    if env::var_os("CLAIMWATCH_LIVE_ARXIV").is_none() {
        println!("CLAIMWATCH_LIVE_ARXIV is not set, so the real arXiv fetch is skipped.");
        return;
    }
    let cached = load_source(&fixtures().join("arxiv-v2.json")).unwrap();
    let mut fetcher = Fetcher::new(HttpTransport::new().unwrap(), SystemClock::new());
    // The one real request.
    let latest = fetcher
        .version("2609.04318", 2)
        .expect("a real fetch of arXiv v2");
    assert_eq!(latest.paper_id, "2609.04318");
    assert_eq!(latest.version, 2);
    assert_eq!(latest.source_url(), "https://arxiv.org/abs/2609.04318v2");

    // The real text holds the verified phrase and clause, exactly as cached.
    assert_eq!(
        locate_candidate_excerpt(&latest.abstract_text).as_deref(),
        Some(cached.excerpt.as_str()),
        "the live v2 abstract no longer matches the cached evidence"
    );

    // Run it through the real evidence and check path on a fresh database.
    let dir = env::temp_dir().join(format!("claimwatch-live-arxiv-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let draft = dir.join("draft.md");
    fs::copy(fixtures().join("draft.md"), &draft).unwrap();
    let mut db = open_database(&dir.join("live.sqlite3")).unwrap();
    save_pin(
        &mut db,
        CLAIM,
        &draft,
        1,
        load_source(&fixtures().join("arxiv-v1.json")).unwrap(),
    )
    .unwrap();
    let already_fetched = latest.clone();
    let mut answer = move |_: &str, _: Option<u32>| Ok(already_fetched.clone());
    let Ok(resolved @ Resolved::Candidate { .. }) =
        resolve(&db, CLAIM, cached.clone(), Some(2), Some(&mut answer))
    else {
        panic!("expected a live candidate");
    };
    let baseline = load_source(&fixtures().join("arxiv-v1.json")).unwrap();
    let prefix = fs::read_to_string(fixtures().join("arxiv-v2-comparison-prefix.txt")).unwrap();
    let scripted = json!({
        "v1": {"planet": "K2-18 b", "quantity": "maximum hydrogen-helium mass fraction",
            "qualifier": "up_to", "multiplier": 5, "quote": baseline.excerpt},
        "v2": {"planet": "K2-18 b", "quantity": "maximum hydrogen-helium mass fraction",
            "quote": format!("{} {}", prefix.trim_end(), cached.excerpt), "results": [
            {"qualifier": "about", "multiplier": 3, "temperature_k": 300, "pressure_bar": 1},
            {"qualifier": "about", "multiplier": 10, "temperature_k": 600, "pressure_bar": 1}
        ]}
    })
    .to_string();
    let checked = check_resolved(&mut db, CLAIM, resolved, |_| {
        Ok(Generated {
            text: Some(scripted),
            elapsed: Duration::from_millis(1),
            request_id: Some("scripted-1".into()),
        })
    })
    .unwrap();
    assert_eq!(checked.status, CheckStatus::Created);
    assert_eq!(checked.item.evidence, EvidenceSource::Live);
    assert_eq!(checked.evidence.fetch, FetchOutcome::Fetched { version: 2 });
    assert!(checked.item.suggested_edit.is_some(), "a verified edit");
    drop(db);
    let _ = fs::remove_dir_all(&dir);
}
