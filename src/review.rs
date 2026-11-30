//! Saves at most one review item per claim, baseline version, and candidate version.
//!
//! `check` compares a saved pin with a newer cached excerpt. A verified change
//! saves a review item with the suggested edit. An answer that fails
//! verification saves a review request without an edit. A supported provider
//! failure saves nothing and stays distinct. The first saved row wins and a
//! reviewer's decision is never overwritten. The draft is never opened for
//! writing.

use crate::compare::{Outcome, compare_with, provider};
use crate::evidence::{EvidenceInfo, EvidenceSource, Resolved};
use crate::gemini::{GeminiError, Generated};
use crate::pin::{self, PinError, SourceExcerpt, load_evidence_pair};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::error::Error;
use std::fmt::{self, Display, Formatter};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// One row per claim and version pair. `UNIQUE` makes a repeat safe even when
/// separate processes race, and `state` records the reviewer's decision.
const REVIEW_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS review_items (
    id INTEGER PRIMARY KEY,
    claim_id TEXT NOT NULL,
    paper_id TEXT NOT NULL,
    sentence TEXT NOT NULL,
    draft_path TEXT NOT NULL,
    draft_line INTEGER NOT NULL CHECK (draft_line >= 1),
    baseline_version INTEGER NOT NULL,
    candidate_version INTEGER NOT NULL CHECK (candidate_version > baseline_version),
    baseline_url TEXT NOT NULL,
    baseline_quote TEXT NOT NULL,
    baseline_sha256 TEXT NOT NULL,
    candidate_url TEXT NOT NULL,
    candidate_quote TEXT NOT NULL,
    reason TEXT NOT NULL,
    suggested_edit TEXT,
    state TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'accepted', 'rejected')),
    evidence TEXT NOT NULL DEFAULT 'cached' CHECK (evidence IN ('live', 'cached')),
    UNIQUE (claim_id, baseline_version, candidate_version)
);";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewState {
    Open,
    Accepted,
    Rejected,
}

impl ReviewState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Accepted => "accepted",
            Self::Rejected => "rejected",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        [Self::Open, Self::Accepted, Self::Rejected]
            .into_iter()
            .find(|state| state.as_str() == text)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewItem {
    pub claim_id: String,
    pub paper_id: String,
    pub sentence: String,
    pub draft_path: PathBuf,
    pub draft_line: u32,
    pub baseline_version: u32,
    pub candidate_version: u32,
    pub baseline_url: String,
    pub baseline_quote: String,
    pub baseline_sha256: String,
    pub candidate_url: String,
    pub candidate_quote: String,
    pub reason: String,
    pub suggested_edit: Option<String>,
    pub state: ReviewState,
    /// Whether the candidate quote came from a live arXiv fetch or the cache.
    pub evidence: EvidenceSource,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CheckStatus {
    /// This call saved the review item.
    Created,
    /// The item was already saved, so this call changed nothing.
    Existing,
}

#[derive(Debug)]
pub struct Checked {
    pub status: CheckStatus,
    pub item: ReviewItem,
    /// Present only when this call made a provider request.
    pub elapsed: Option<Duration>,
    pub request_id: Option<String>,
    /// Where this call's evidence came from, and why (for example a fallback).
    pub evidence: EvidenceInfo,
}

#[derive(Debug)]
pub enum CheckError {
    Pin(PinError),
    /// The provider failed or timed out. Nothing was saved.
    Provider(GeminiError),
    Database(rusqlite::Error),
    /// A live fetch succeeded and arXiv's newest version is not newer than the
    /// pin. This is a real answer, not a failure. Nothing is saved.
    NoNewerVersion {
        baseline: u32,
        latest: u32,
    },
}

impl Display for CheckError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pin(error) => write!(f, "{error}"),
            Self::Provider(error) => write!(f, "{error}"),
            Self::NoNewerVersion { baseline, latest } => write!(
                f,
                "arXiv's newest version is v{latest} and the pin is v{baseline}, so there is nothing newer."
            ),
            Self::Database(error) => {
                write!(f, "SQLite could not complete the operation ({error}).")
            }
        }
    }
}

impl Error for CheckError {}

impl From<PinError> for CheckError {
    fn from(error: PinError) -> Self {
        Self::Pin(error)
    }
}

impl From<rusqlite::Error> for CheckError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error)
    }
}

/// Opens the pin database and adds the review table when it is missing.
pub fn open_database(path: &Path) -> Result<Connection, PinError> {
    let db = pin::open_database(path)?;
    db.execute_batch(REVIEW_SCHEMA)?;
    add_evidence_column_if_missing(&db)?;
    Ok(db)
}

/// Databases made before evidence was labelled have no `evidence` column.
/// Their rows all used cached evidence, which is the column's default.
fn add_evidence_column_if_missing(db: &Connection) -> Result<(), rusqlite::Error> {
    let present = |db: &Connection| -> Result<bool, rusqlite::Error> {
        db.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('review_items') WHERE name = 'evidence'",
            [],
            |row| row.get::<_, i64>(0).map(|count| count > 0),
        )
    };
    if present(db)? {
        return Ok(());
    }
    let added = db.execute_batch(
        "ALTER TABLE review_items ADD COLUMN evidence TEXT NOT NULL DEFAULT 'cached' \
         CHECK (evidence IN ('live', 'cached'))",
    );
    // Another process may have added it between the check and the change.
    match added {
        Ok(()) => Ok(()),
        Err(_) if present(db)? => Ok(()),
        Err(error) => Err(error),
    }
}

/// Checks a saved pin against a cached newer excerpt with the live provider.
pub fn check(
    db: &mut Connection,
    claim_id: &str,
    candidate: SourceExcerpt,
) -> Result<Checked, CheckError> {
    check_with(db, claim_id, candidate, provider)
}

/// Checks a saved pin with any provider. The provider call never runs inside
/// a write transaction.
pub fn check_with(
    db: &mut Connection,
    claim_id: &str,
    candidate: SourceExcerpt,
    generate: impl FnOnce(&str) -> Result<Generated, GeminiError>,
) -> Result<Checked, CheckError> {
    check_with_evidence(db, claim_id, candidate, EvidenceInfo::cached(), generate)
}

/// Checks evidence that was chosen by [`crate::evidence::resolve`]. A resolved
/// "nothing newer" is returned as [`CheckError::NoNewerVersion`].
pub fn check_resolved(
    db: &mut Connection,
    claim_id: &str,
    resolved: Resolved,
    generate: impl FnOnce(&str) -> Result<Generated, GeminiError>,
) -> Result<Checked, CheckError> {
    match resolved {
        Resolved::Candidate { candidate, info } => {
            check_with_evidence(db, claim_id, candidate, info, generate)
        }
        Resolved::NoNewerVersion {
            baseline, latest, ..
        } => Err(CheckError::NoNewerVersion { baseline, latest }),
    }
}

/// Like [`check_with`], for a candidate whose source is labelled.
pub fn check_with_evidence(
    db: &mut Connection,
    claim_id: &str,
    candidate: SourceExcerpt,
    evidence: EvidenceInfo,
    generate: impl FnOnce(&str) -> Result<Generated, GeminiError>,
) -> Result<Checked, CheckError> {
    let pair = load_evidence_pair(db, claim_id, candidate)?;
    let baseline_version = pair.pin.baseline.version;
    let candidate_version = pair.candidate.version;
    // A saved item answers a repeat without spending a provider request.
    if let Some(item) = find_item(db, claim_id, baseline_version, candidate_version)? {
        return Ok(Checked {
            status: CheckStatus::Existing,
            item,
            elapsed: None,
            request_id: None,
            evidence,
        });
    }
    // The provider runs before any write transaction opens.
    let comparison = compare_with(&pair, generate).map_err(CheckError::Provider)?;
    let (reason, suggested_edit) = match comparison.outcome {
        Outcome::ProposedEdit { sentence, reason } => (reason.to_owned(), Some(sentence)),
        Outcome::NeedsReview { reason } => (reason.to_owned(), None),
    };
    let item = ReviewItem {
        claim_id: pair.pin.claim_id,
        paper_id: pair.pin.baseline.paper_id,
        sentence: pair.pin.sentence,
        draft_path: pair.pin.draft_path,
        draft_line: pair.pin.draft_line,
        baseline_version,
        candidate_version,
        baseline_url: pair.pin.baseline.source_url,
        baseline_quote: pair.pin.baseline.excerpt,
        baseline_sha256: pair.pin.baseline_sha256,
        candidate_url: pair.candidate.source_url,
        candidate_quote: pair.candidate.excerpt,
        reason,
        suggested_edit,
        state: ReviewState::Open,
        evidence: evidence.source,
    };
    let (item, created) = save_item(db, item)?;
    Ok(Checked {
        status: if created {
            CheckStatus::Created
        } else {
            CheckStatus::Existing
        },
        item,
        elapsed: comparison.elapsed,
        request_id: comparison.request_id,
        evidence,
    })
}

/// Saves the item unless one exists for the same claim and versions.
/// Returns the stored row and whether this call created it.
pub fn save_item(db: &mut Connection, item: ReviewItem) -> Result<(ReviewItem, bool), CheckError> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let inserted = tx.execute(
        "INSERT INTO review_items (
            claim_id, paper_id, sentence, draft_path, draft_line, baseline_version,
            candidate_version, baseline_url, baseline_quote, baseline_sha256,
            candidate_url, candidate_quote, reason, suggested_edit, evidence
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
        ON CONFLICT (claim_id, baseline_version, candidate_version) DO NOTHING",
        params![
            item.claim_id,
            item.paper_id,
            item.sentence,
            item.draft_path.to_string_lossy(),
            item.draft_line,
            item.baseline_version,
            item.candidate_version,
            item.baseline_url,
            item.baseline_quote,
            item.baseline_sha256,
            item.candidate_url,
            item.candidate_quote,
            item.reason,
            item.suggested_edit,
            item.evidence.as_str(),
        ],
    )?;
    // Whoever saved first wins. Read back the stored row, which keeps any
    // reviewer decision, instead of the item this call tried to save.
    let stored = find_item(
        &tx,
        &item.claim_id,
        item.baseline_version,
        item.candidate_version,
    )?
    .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    tx.commit()?;
    Ok((stored, inserted == 1))
}

/// Reads the saved item for a claim and version pair.
pub fn find_item(
    db: &Connection,
    claim_id: &str,
    baseline_version: u32,
    candidate_version: u32,
) -> Result<Option<ReviewItem>, rusqlite::Error> {
    db.query_row(
        "SELECT claim_id, paper_id, sentence, draft_path, draft_line, baseline_version,
                candidate_version, baseline_url, baseline_quote, baseline_sha256,
                candidate_url, candidate_quote, reason, suggested_edit, state, evidence
         FROM review_items
         WHERE claim_id = ?1 AND baseline_version = ?2 AND candidate_version = ?3",
        params![claim_id, baseline_version, candidate_version],
        |row| {
            let state: String = row.get(14)?;
            let evidence: String = row.get(15)?;
            Ok(ReviewItem {
                claim_id: row.get(0)?,
                paper_id: row.get(1)?,
                sentence: row.get(2)?,
                draft_path: PathBuf::from(row.get::<_, String>(3)?),
                draft_line: row.get(4)?,
                baseline_version: row.get(5)?,
                candidate_version: row.get(6)?,
                baseline_url: row.get(7)?,
                baseline_quote: row.get(8)?,
                baseline_sha256: row.get(9)?,
                candidate_url: row.get(10)?,
                candidate_quote: row.get(11)?,
                reason: row.get(12)?,
                suggested_edit: row.get(13)?,
                state: ReviewState::parse(&state).ok_or_else(|| {
                    rusqlite::Error::InvalidColumnType(
                        14,
                        "state".into(),
                        rusqlite::types::Type::Text,
                    )
                })?,
                evidence: EvidenceSource::parse(&evidence).ok_or_else(|| {
                    rusqlite::Error::InvalidColumnType(
                        15,
                        "evidence".into(),
                        rusqlite::types::Type::Text,
                    )
                })?,
            })
        },
    )
    .optional()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::pin::{load_source, save_pin};
    use serde_json::json;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Barrier};
    use std::{fs, thread};

    const CLAIM: &str = "k2-18b-max-hhe";

    pub(crate) fn fixtures() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/claimwatch")
    }

    /// A scratch directory with a copy of the draft and a seeded pin.
    pub(crate) struct Workspace {
        dir: PathBuf,
        pub(crate) db_path: PathBuf,
        pub(crate) draft: PathBuf,
    }

    impl Workspace {
        pub(crate) fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "claimwatch-review-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            let draft = dir.join("draft.md");
            fs::copy(fixtures().join("draft.md"), &draft).unwrap();
            let db_path = dir.join("claimwatch.sqlite3");
            let mut db = open_database(&db_path).unwrap();
            let baseline = load_source(&fixtures().join("arxiv-v1.json")).unwrap();
            save_pin(&mut db, CLAIM, &draft, 1, baseline).unwrap();
            Self {
                dir,
                db_path,
                draft,
            }
        }

        pub(crate) fn db(&self) -> Connection {
            open_database(&self.db_path).unwrap()
        }
    }

    impl Drop for Workspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    pub(crate) fn candidate() -> SourceExcerpt {
        load_source(&fixtures().join("arxiv-v2.json")).unwrap()
    }

    pub(crate) fn rows(db: &Connection) -> i64 {
        db.query_row("SELECT COUNT(*) FROM review_items", [], |row| row.get(0))
            .unwrap()
    }

    pub(crate) fn good_answer() -> String {
        let baseline = load_source(&fixtures().join("arxiv-v1.json")).unwrap();
        let prefix = fs::read_to_string(fixtures().join("arxiv-v2-comparison-prefix.txt")).unwrap();
        json!({
            "v1": {"planet": "K2-18 b", "quantity": "maximum hydrogen-helium mass fraction",
                "qualifier": "up_to", "multiplier": 5, "quote": baseline.excerpt},
            "v2": {"planet": "K2-18 b", "quantity": "maximum hydrogen-helium mass fraction",
                "quote": format!("{} {}", prefix.trim_end(), candidate().excerpt), "results": [
                {"qualifier": "about", "multiplier": 3, "temperature_k": 300, "pressure_bar": 1},
                {"qualifier": "about", "multiplier": 10, "temperature_k": 600, "pressure_bar": 1}
            ]}
        })
        .to_string()
    }

    pub(crate) fn reply(text: &str) -> Result<Generated, GeminiError> {
        Ok(Generated {
            text: Some(text.to_owned()),
            elapsed: Duration::from_millis(23),
            request_id: Some("test-1".into()),
        })
    }

    #[test]
    fn a_verified_change_saves_one_item_with_the_edit_and_evidence() {
        let space = Workspace::new();
        let mut db = space.db();
        let checked = check_with(&mut db, CLAIM, candidate(), |_| reply(&good_answer())).unwrap();
        assert_eq!(checked.status, CheckStatus::Created);
        assert_eq!(checked.elapsed, Some(Duration::from_millis(23)));
        assert_eq!(checked.request_id.as_deref(), Some("test-1"));
        let item = checked.item;
        assert_eq!(item.claim_id, CLAIM);
        assert_eq!((item.baseline_version, item.candidate_version), (1, 2));
        assert_eq!(item.draft_path, space.draft);
        assert_eq!(item.draft_line, 1);
        assert_eq!(item.state, ReviewState::Open);
        assert_eq!(
            item.suggested_edit.as_deref(),
            Some(
                "Composition gradients can increase K2-18 b's maximum hydrogen-helium mass fraction by about 3× at 300 K and about 10× at 600 K, both at 1 bar."
            )
        );
        assert_eq!(item.baseline_url, "https://arxiv.org/abs/2609.04318v1");
        assert_eq!(item.candidate_url, "https://arxiv.org/abs/2609.04318v2");
        assert!(item.baseline_quote.contains("factor of five"));
        assert!(item.candidate_quote.contains("about three"));
        assert_eq!(
            item.baseline_sha256,
            "7e997cb8342d029e6e5386c0d98379a635c42f5a77375f0199b1a20e3a9c0d15"
        );
        assert!(!item.reason.is_empty());
        assert_eq!(rows(&db), 1);
        // Reading it back gives the same row.
        assert_eq!(find_item(&db, CLAIM, 1, 2).unwrap(), Some(item));
    }

    #[test]
    fn a_repeat_returns_the_saved_item_without_a_provider_request() {
        let space = Workspace::new();
        let mut db = space.db();
        let first = check_with(&mut db, CLAIM, candidate(), |_| reply(&good_answer())).unwrap();
        let again = check_with(&mut db, CLAIM, candidate(), |_| {
            panic!("a saved item must not reach the provider")
        })
        .unwrap();
        assert_eq!(again.status, CheckStatus::Existing);
        assert_eq!(again.item, first.item);
        assert!(again.elapsed.is_none() && again.request_id.is_none());
        assert_eq!(rows(&db), 1);
    }

    #[test]
    fn an_invalid_answer_saves_a_review_request_without_an_edit() {
        let space = Workspace::new();
        let mut db = space.db();
        let checked = check_with(&mut db, CLAIM, candidate(), |_| reply("not JSON")).unwrap();
        assert_eq!(checked.status, CheckStatus::Created);
        assert_eq!(checked.item.suggested_edit, None);
        assert!(checked.item.reason.contains("JSON"));
        assert_eq!(checked.item.state, ReviewState::Open);
        assert_eq!(rows(&db), 1);
    }

    #[test]
    fn a_provider_failure_saves_nothing_and_stays_distinct() {
        let space = Workspace::new();
        let mut db = space.db();
        let result = check_with(&mut db, CLAIM, candidate(), |_| Err(GeminiError::Timeout));
        assert!(matches!(
            result,
            Err(CheckError::Provider(GeminiError::Timeout))
        ));
        assert_eq!(rows(&db), 0);
    }

    #[test]
    fn missing_pins_and_old_candidates_fail_before_any_provider_request() {
        let space = Workspace::new();
        let mut db = space.db();
        let result = check_with(&mut db, "no-such-claim", candidate(), |_| {
            panic!("an unknown claim must not reach the provider")
        });
        assert!(matches!(
            result,
            Err(CheckError::Pin(PinError::PinNotFound { .. }))
        ));
        let mut old = candidate();
        old.version = 1;
        let result = check_with(&mut db, CLAIM, old, |_| {
            panic!("an old candidate must not reach the provider")
        });
        assert!(matches!(
            result,
            Err(CheckError::Pin(PinError::CandidateNotNewer { .. }))
        ));
        assert_eq!(rows(&db), 0);
    }

    #[test]
    fn the_first_row_wins_and_a_reviewer_decision_survives() {
        let space = Workspace::new();
        let mut db = space.db();
        let first = check_with(&mut db, CLAIM, candidate(), |_| reply(&good_answer()))
            .unwrap()
            .item;
        db.execute("UPDATE review_items SET state = 'accepted'", [])
            .unwrap();
        let mut conflicting = first.clone();
        conflicting.reason = "a later, different reason".into();
        conflicting.suggested_edit = None;
        let (stored, created) = save_item(&mut db, conflicting).unwrap();
        assert!(!created);
        assert_eq!(stored.state, ReviewState::Accepted);
        assert_eq!(stored.reason, first.reason);
        assert_eq!(stored.suggested_edit, first.suggested_edit);
        assert_eq!(rows(&db), 1);
    }

    #[test]
    fn the_schema_itself_rejects_a_duplicate_version_pair() {
        let space = Workspace::new();
        let mut db = space.db();
        check_with(&mut db, CLAIM, candidate(), |_| reply(&good_answer())).unwrap();
        let duplicate = db.execute(
            "INSERT INTO review_items (
                claim_id, paper_id, sentence, draft_path, draft_line, baseline_version,
                candidate_version, baseline_url, baseline_quote, baseline_sha256,
                candidate_url, candidate_quote, reason
            ) VALUES (?1, 'p', 's', 'd', 1, 1, 2, 'u', 'q', 'h', 'u', 'q', 'r')",
            [CLAIM],
        );
        let error = duplicate.unwrap_err();
        assert!(
            matches!(error, rusqlite::Error::SqliteFailure(ref e, _)
                if e.code == rusqlite::ErrorCode::ConstraintViolation),
            "{error}"
        );
        assert_eq!(rows(&db), 1);
    }

    #[test]
    fn concurrent_connections_create_exactly_one_row() {
        let space = Workspace::new();
        let barrier = Arc::new(Barrier::new(8));
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let path = space.db_path.clone();
                let barrier = Arc::clone(&barrier);
                thread::spawn(move || {
                    // Each worker has its own connection, as separate processes would.
                    let mut db = open_database(&path).unwrap();
                    barrier.wait();
                    check_with(&mut db, CLAIM, candidate(), |_| reply(&good_answer())).unwrap()
                })
            })
            .collect();
        let results: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
        let created = results
            .iter()
            .filter(|checked| checked.status == CheckStatus::Created)
            .count();
        assert_eq!(created, 1);
        assert!(results.windows(2).all(|pair| pair[0].item == pair[1].item));
        assert_eq!(rows(&space.db()), 1);
    }

    #[test]
    fn checking_never_changes_the_draft() {
        let space = Workspace::new();
        let before = fs::read(&space.draft).unwrap();
        let modified = fs::metadata(&space.draft).unwrap().modified().unwrap();
        let mut db = space.db();
        check_with(&mut db, CLAIM, candidate(), |_| reply(&good_answer())).unwrap();
        check_with(&mut db, CLAIM, candidate(), |_| reply("not JSON")).unwrap();
        assert_eq!(fs::read(&space.draft).unwrap(), before);
        assert_eq!(
            fs::metadata(&space.draft).unwrap().modified().unwrap(),
            modified
        );
    }
}
