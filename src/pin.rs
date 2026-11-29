use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::error::Error;
use std::fmt::{self, Display, Formatter};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// A cached excerpt from a specific paper version.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct SourceExcerpt {
    pub paper_id: String,
    pub version: u32,
    pub source_url: String,
    pub excerpt: String,
}

/// The immutable draft anchor and baseline stored under one claim ID.
#[derive(Debug, Eq, PartialEq)]
pub struct Pin {
    pub claim_id: String,
    pub draft_path: PathBuf,
    pub draft_line: u32,
    pub sentence: String,
    pub baseline: SourceExcerpt,
    pub baseline_sha256: String,
}

#[derive(Debug)]
pub struct EvidencePair {
    pub pin: Pin,
    pub candidate: SourceExcerpt,
}

#[derive(Debug)]
pub enum PinError {
    ReadFile {
        path: PathBuf,
        source: io::Error,
    },
    InvalidFixture {
        path: PathBuf,
        source: serde_json::Error,
    },
    InvalidDraftPath(PathBuf),
    MissingDraftLine {
        path: PathBuf,
        line: u32,
    },
    BlankDraftLine {
        path: PathBuf,
        line: u32,
    },
    Database(rusqlite::Error),
    Conflict {
        claim_id: String,
    },
    PinNotFound {
        claim_id: String,
    },
    PaperMismatch {
        baseline: String,
        candidate: String,
    },
    CandidateNotNewer {
        baseline: u32,
        candidate: u32,
    },
}

impl Display for PinError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReadFile { path, source } => {
                write!(f, "Could not read {} ({source}).", path.display())
            }
            Self::InvalidFixture { path, source } => {
                write!(f, "Invalid source fixture {} ({source}).", path.display())
            }
            Self::InvalidDraftPath(path) => write!(
                f,
                "Draft path {} cannot be stored as UTF-8 text.",
                path.display()
            ),
            Self::MissingDraftLine { path, line } => write!(
                f,
                "Draft line {line} does not exist in {}. Line numbers start at 1.",
                path.display()
            ),
            Self::BlankDraftLine { path, line } => {
                write!(f, "Draft line {line} in {} is blank.", path.display())
            }
            Self::Database(error) => {
                write!(f, "SQLite could not complete the operation ({error}).")
            }
            Self::Conflict { claim_id } => write!(
                f,
                "Claim ID {claim_id:?} is already pinned with different data."
            ),
            Self::PinNotFound { claim_id } => write!(f, "No pin exists for claim ID {claim_id:?}."),
            Self::PaperMismatch {
                baseline,
                candidate,
            } => write!(
                f,
                "Candidate paper {candidate:?} does not match baseline paper {baseline:?}."
            ),
            Self::CandidateNotNewer {
                baseline,
                candidate,
            } => write!(
                f,
                "Candidate version {candidate} must be newer than baseline version {baseline}."
            ),
        }
    }
}

impl Error for PinError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::ReadFile { source, .. } => Some(source),
            Self::InvalidFixture { source, .. } => Some(source),
            Self::Database(source) => Some(source),
            _ => None,
        }
    }
}

impl From<rusqlite::Error> for PinError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error)
    }
}

/// Opens or creates a SQLite file and initializes the pin table.
pub fn open_database(path: &Path) -> Result<Connection, PinError> {
    let db = Connection::open(path)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS pins (
            claim_id TEXT PRIMARY KEY NOT NULL,
            draft_path TEXT NOT NULL,
            draft_line INTEGER NOT NULL CHECK (draft_line >= 1),
            sentence TEXT NOT NULL,
            paper_id TEXT NOT NULL,
            baseline_version INTEGER NOT NULL,
            baseline_url TEXT NOT NULL,
            baseline_excerpt TEXT NOT NULL,
            baseline_sha256 TEXT NOT NULL
        ) WITHOUT ROWID;",
    )?;
    Ok(db)
}

/// Loads a cached fixture without changing its excerpt or URL.
pub fn load_source(path: &Path) -> Result<SourceExcerpt, PinError> {
    serde_json::from_str(&read_text(path)?).map_err(|source| PinError::InvalidFixture {
        path: path.to_path_buf(),
        source,
    })
}

/// Saves the exact selected draft line and baseline, or reuses an identical pin.
pub fn save_pin(
    db: &mut Connection,
    claim_id: &str,
    draft_path: &Path,
    draft_line: u32,
    baseline: SourceExcerpt,
) -> Result<(), PinError> {
    let path_text = draft_path
        .to_str()
        .ok_or_else(|| PinError::InvalidDraftPath(draft_path.to_path_buf()))?;
    let draft = read_text(draft_path)?;
    let sentence = draft_line
        .checked_sub(1)
        .and_then(|index| draft.lines().nth(index as usize))
        .ok_or_else(|| PinError::MissingDraftLine {
            path: draft_path.to_path_buf(),
            line: draft_line,
        })?;
    if sentence.trim().is_empty() {
        return Err(PinError::BlankDraftLine {
            path: draft_path.to_path_buf(),
            line: draft_line,
        });
    }

    let pin = Pin {
        claim_id: claim_id.to_owned(),
        draft_path: draft_path.to_path_buf(),
        draft_line,
        sentence: sentence.to_owned(),
        baseline_sha256: excerpt_hash(&baseline.excerpt),
        baseline,
    };
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let inserted = tx.execute(
        "INSERT INTO pins (
            claim_id, draft_path, draft_line, sentence, paper_id,
            baseline_version, baseline_url, baseline_excerpt, baseline_sha256
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
        ON CONFLICT (claim_id) DO NOTHING",
        params![
            pin.claim_id,
            path_text,
            pin.draft_line,
            pin.sentence,
            pin.baseline.paper_id,
            pin.baseline.version,
            pin.baseline.source_url,
            pin.baseline.excerpt,
            pin.baseline_sha256,
        ],
    )?;
    if inserted == 0 {
        let stored = load_pin(&tx, claim_id)?;
        // Compare the exact spelling because Path equality normalizes components.
        if stored.draft_path.as_os_str() != draft_path.as_os_str() || stored != pin {
            return Err(PinError::Conflict {
                claim_id: pin.claim_id,
            });
        }
    }
    tx.commit()?;
    Ok(())
}

/// Reads a saved pin by its unique claim ID.
pub fn load_pin(db: &Connection, claim_id: &str) -> Result<Pin, PinError> {
    db.query_row(
        "SELECT claim_id, draft_path, draft_line, sentence, paper_id,
                baseline_version, baseline_url, baseline_excerpt, baseline_sha256
         FROM pins WHERE claim_id = ?1",
        [claim_id],
        |row| {
            Ok(Pin {
                claim_id: row.get(0)?,
                draft_path: PathBuf::from(row.get::<_, String>(1)?),
                draft_line: row.get(2)?,
                sentence: row.get(3)?,
                baseline: SourceExcerpt {
                    paper_id: row.get(4)?,
                    version: row.get(5)?,
                    source_url: row.get(6)?,
                    excerpt: row.get(7)?,
                },
                baseline_sha256: row.get(8)?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| PinError::PinNotFound {
        claim_id: claim_id.to_owned(),
    })
}

/// Loads the pin and pairs it with a newer cached excerpt from the same paper.
pub fn load_evidence_pair(
    db: &Connection,
    claim_id: &str,
    candidate: SourceExcerpt,
) -> Result<EvidencePair, PinError> {
    let pin = load_pin(db, claim_id)?;
    if candidate.paper_id != pin.baseline.paper_id {
        return Err(PinError::PaperMismatch {
            baseline: pin.baseline.paper_id,
            candidate: candidate.paper_id,
        });
    }
    if candidate.version <= pin.baseline.version {
        return Err(PinError::CandidateNotNewer {
            baseline: pin.baseline.version,
            candidate: candidate.version,
        });
    }
    Ok(EvidencePair { pin, candidate })
}

fn read_text(path: &Path) -> Result<String, PinError> {
    fs::read_to_string(path).map_err(|source| PinError::ReadFile {
        path: path.to_path_buf(),
        source,
    })
}

pub(crate) fn excerpt_hash(excerpt: &str) -> String {
    format!("{:x}", Sha256::digest(excerpt.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    const CLAIM_ID: &str = "k2-18b-max-hhe";
    const PAPER_ID: &str = "2609.04318";
    const SENTENCE: &str = "Composition gradients can increase K2-18 b's maximum hydrogen-helium mass fraction by up to a factor of five.";
    const BASELINE_EXCERPT: &str = "the maximum hydrogen-helium (H-He) mass fraction can increase by up to a factor of five for K2-18 b.";
    const CANDIDATE_EXCERPT: &str = "for K2-18 b by a factor of about three at a 1 bar temperature of 300 K and of about ten at 600 K";
    const BASELINE_HASH: &str = "7e997cb8342d029e6e5386c0d98379a635c42f5a77375f0199b1a20e3a9c0d15";

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "claimwatch-tests-{}-{stamp}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn join(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures")
            .join("claimwatch")
            .join(name)
    }

    #[test]
    fn reopens_a_real_database_and_preserves_both_exact_sources_and_the_draft() {
        let temp = TestDirectory::new();
        let db_path = temp.join("pins.sqlite3");
        let draft_path = fixture("draft.md");
        let draft_before = fs::read(&draft_path).unwrap();
        let baseline = load_source(&fixture("arxiv-v1.json")).unwrap();
        let candidate = load_source(&fixture("arxiv-v2.json")).unwrap();
        {
            let mut db = open_database(&db_path).unwrap();
            save_pin(&mut db, CLAIM_ID, &draft_path, 1, baseline).unwrap();
        }

        let reopened = open_database(&db_path).unwrap();
        let pair = load_evidence_pair(&reopened, CLAIM_ID, candidate).unwrap();
        assert_eq!(
            pair.pin,
            Pin {
                claim_id: CLAIM_ID.to_owned(),
                draft_path: draft_path.clone(),
                draft_line: 1,
                sentence: SENTENCE.to_owned(),
                baseline: SourceExcerpt {
                    paper_id: PAPER_ID.to_owned(),
                    version: 1,
                    source_url: "https://arxiv.org/abs/2609.04318v1".to_owned(),
                    excerpt: BASELINE_EXCERPT.to_owned(),
                },
                baseline_sha256: BASELINE_HASH.to_owned(),
            }
        );
        assert_eq!(
            pair.candidate,
            SourceExcerpt {
                paper_id: PAPER_ID.to_owned(),
                version: 2,
                source_url: "https://arxiv.org/abs/2609.04318v2".to_owned(),
                excerpt: CANDIDATE_EXCERPT.to_owned(),
            }
        );
        assert_eq!(fs::read(&draft_path).unwrap(), draft_before);
    }

    #[test]
    fn hashes_the_exact_excerpt_bytes() {
        assert_eq!(
            excerpt_hash("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_ne!(excerpt_hash("abc"), excerpt_hash("abc "));
    }

    #[test]
    fn repeated_pin_reuses_the_row_and_conflict_preserves_it() {
        let temp = TestDirectory::new();
        let mut db = open_database(&temp.join("pins.sqlite3")).unwrap();
        let draft = fixture("draft.md");
        let baseline = load_source(&fixture("arxiv-v1.json")).unwrap();
        save_pin(&mut db, CLAIM_ID, &draft, 1, baseline.clone()).unwrap();
        let original = load_pin(&db, CLAIM_ID).unwrap();
        save_pin(&mut db, CLAIM_ID, &draft, 1, baseline.clone()).unwrap();
        let alternate_path = draft.parent().unwrap().join(".").join("draft.md");
        assert!(matches!(
            save_pin(&mut db, CLAIM_ID, &alternate_path, 1, baseline.clone()),
            Err(PinError::Conflict { .. })
        ));
        let changed = SourceExcerpt {
            excerpt: "An alternate excerpt.".into(),
            ..baseline
        };
        assert!(matches!(
            save_pin(&mut db, CLAIM_ID, &draft, 1, changed),
            Err(PinError::Conflict { .. })
        ));
        assert_eq!(load_pin(&db, CLAIM_ID).unwrap(), original);
        let rows: u32 = db
            .query_row("SELECT COUNT(*) FROM pins", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 1);
    }

    #[test]
    fn rejects_other_papers_and_non_forward_versions() {
        let temp = TestDirectory::new();
        let mut db = open_database(&temp.join("pins.sqlite3")).unwrap();
        let baseline = load_source(&fixture("arxiv-v1.json")).unwrap();
        save_pin(&mut db, CLAIM_ID, &fixture("draft.md"), 1, baseline).unwrap();
        let candidate = load_source(&fixture("arxiv-v2.json")).unwrap();
        let wrong_paper = SourceExcerpt {
            paper_id: "0000.00000".into(),
            ..candidate.clone()
        };
        let error = load_evidence_pair(&db, CLAIM_ID, wrong_paper).unwrap_err();
        assert!(matches!(error, PinError::PaperMismatch { .. }));
        assert!(error.to_string().contains("paper"));
        for version in [1, 0] {
            let stale = SourceExcerpt {
                version,
                ..candidate.clone()
            };
            let error = load_evidence_pair(&db, CLAIM_ID, stale).unwrap_err();
            assert!(matches!(error, PinError::CandidateNotNewer { .. }));
            assert!(error.to_string().contains("newer"));
        }
    }

    #[test]
    fn rejects_missing_and_blank_lines_and_preserves_nonblank_whitespace() {
        let temp = TestDirectory::new();
        let mut db = open_database(&temp.join("pins.sqlite3")).unwrap();
        let draft = temp.join("draft.md");
        fs::write(&draft, b"Heading\r\n \t\r\n  Exact sentence. \r\n").unwrap();
        let baseline = load_source(&fixture("arxiv-v1.json")).unwrap();
        for line in [0, 4] {
            let error = save_pin(&mut db, CLAIM_ID, &draft, line, baseline.clone()).unwrap_err();
            assert!(matches!(error, PinError::MissingDraftLine { .. }));
            assert!(error.to_string().contains("does not exist"));
        }
        let error = save_pin(&mut db, CLAIM_ID, &draft, 2, baseline.clone()).unwrap_err();
        assert!(matches!(error, PinError::BlankDraftLine { .. }));
        assert!(error.to_string().contains("blank"));
        assert!(matches!(
            load_pin(&db, CLAIM_ID),
            Err(PinError::PinNotFound { .. })
        ));

        save_pin(&mut db, CLAIM_ID, &draft, 3, baseline).unwrap();
        assert_eq!(
            load_pin(&db, CLAIM_ID).unwrap().sentence,
            "  Exact sentence. "
        );
    }
}
