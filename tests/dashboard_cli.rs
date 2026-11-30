//! Drives the real `claimwatch dashboard` binary.
//!
//! It starts the server on an ephemeral port, talks to it over TCP, and checks
//! what an outsider could observe: that it listens on loopback only (read from
//! the kernel's socket table on Linux), that stored text is escaped, that an
//! empty or missing database renders calmly, that nothing is ever written, and
//! that Ctrl+C stops it cleanly.

use claimwatch::pin::{load_source, save_pin};
use claimwatch::review::open_database;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(target_os = "linux")]
use std::thread;
use std::time::Duration;
#[cfg(target_os = "linux")]
use std::time::Instant;

const HOSTILE: &str = "<script>alert('x')</script><img src=x onerror=alert(1)>";

struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "claimwatch-dashboard-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        Self { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    /// A database with one pin whose draft line is `sentence`, and one review item.
    fn seeded_db(&self, sentence: &str, reason: &str) -> PathBuf {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/claimwatch");
        let draft = self.path("draft.md");
        fs::write(&draft, format!("{sentence}\n")).unwrap();
        let db_path = self.path("c.sqlite3");
        let mut db = open_database(&db_path).unwrap();
        let baseline = load_source(&fixtures.join("arxiv-v1.json")).unwrap();
        save_pin(&mut db, "k2-18b-max-hhe", &draft, 1, baseline).unwrap();
        db.execute(
            "INSERT INTO review_items (claim_id, paper_id, sentence, draft_path, draft_line,
                baseline_version, candidate_version, baseline_url, baseline_quote, baseline_sha256,
                candidate_url, candidate_quote, reason, suggested_edit, evidence)
             VALUES ('k2-18b-max-hhe', '2609.04318', 's', 'draft.md', 1, 1, 2,
                'https://arxiv.org/abs/2609.04318v1', ?1, 'h',
                'https://arxiv.org/abs/2609.04318v2', ?1, ?2, ?1, 'live')",
            [sentence, reason],
        )
        .unwrap();
        db_path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

struct Running {
    child: Child,
    port: u16,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start(db: &Path, trace: &Path) -> Running {
    let child = Command::new(env!("CARGO_BIN_EXE_claimwatch"))
        .args(["dashboard", "--db"])
        .arg(db)
        .arg("--trace")
        .arg(trace)
        .args(["--port", "0"])
        .env_remove("GEMINI_API_KEY")
        .env_remove("GEMINI_MODEL")
        .env_remove("CLAIMWATCH_API_URL")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut running = Running { child, port: 0 };
    let mut first_line = String::new();
    BufReader::new(running.child.stdout.as_mut().unwrap())
        .read_line(&mut first_line)
        .unwrap();
    assert!(first_line.contains("read-only, local only"), "{first_line}");
    running.port = first_line
        .split("http://127.0.0.1:")
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .and_then(|port| port.parse().ok())
        .unwrap_or_else(|| panic!("no address in the first line: {first_line:?}"));
    running
}

fn get(port: u16, path: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream
        .write_all(
            format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).unwrap();
    reply
}

#[cfg(target_os = "linux")]
fn interrupt_and_wait(mut running: Running) -> (Option<i32>, String) {
    let signalled = Command::new("kill")
        .args(["-INT", &running.child.id().to_string()])
        .status()
        .unwrap();
    assert!(signalled.success());
    let started = Instant::now();
    while running.child.try_wait().unwrap().is_none() {
        if started.elapsed() > Duration::from_secs(10) {
            let _ = running.child.kill();
            panic!("the dashboard did not stop after Ctrl+C");
        }
        thread::sleep(Duration::from_millis(50));
    }
    let code = running.child.wait().unwrap().code();
    let mut rest = String::new();
    running
        .child
        .stdout
        .as_mut()
        .unwrap()
        .read_to_string(&mut rest)
        .unwrap();
    (code, rest)
}

/// Listening sockets on `port`, as `(local address in hex, state)`, from /proc.
#[cfg(target_os = "linux")]
fn listeners(port: u16) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let Ok(text) = fs::read_to_string(table) else {
            continue;
        };
        for line in text.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if let (Some(local), Some(state)) = (fields.get(1), fields.get(3))
                && let Some((address, hex_port)) = local.rsplit_once(':')
                && u16::from_str_radix(hex_port, 16) == Ok(port)
                && *state == "0A"
            {
                found.push((address.to_owned(), (*state).to_owned()));
            }
        }
    }
    found
}

#[cfg(all(unix, target_os = "linux"))]
#[test]
fn it_listens_on_loopback_only_serves_the_page_and_stops_cleanly_on_ctrl_c() {
    let scratch = Scratch::new();
    let db = scratch.seeded_db("A normal pinned sentence.", "A normal reason.");
    let trace = scratch.path("trace.jsonl");
    fs::write(
        &trace,
        r#"{"event":"tick","tick":1,"at":1700000000,"result":"created_with_edit","evidence":"live","provider":{"mode":"replay","route":"file"},"fetch":{"result":"ok","version":2},"evidence_note":null,"request_id":"replay-1"}"#.to_owned() + "\n",
    )
    .unwrap();
    let running = start(&db, &trace);

    let sockets = listeners(running.port);
    assert!(
        !sockets.is_empty(),
        "the kernel shows no listener on {}",
        running.port
    );
    for (address, _) in &sockets {
        assert_eq!(
            address, "0100007F",
            "must listen on 127.0.0.1 only, not on every interface"
        );
    }

    let before = fs::read(&db).unwrap();
    let page = get(running.port, "/");
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert!(page.contains("A normal pinned sentence."));
    assert!(page.contains("A normal reason."));
    assert!(page.contains("badge live") && page.contains("badge replay"));
    assert!(page.contains("Content-Security-Policy"));
    assert!(page.contains("http-equiv=\"refresh\""));
    assert_eq!(
        fs::read(&db).unwrap(),
        before,
        "serving must not change the database"
    );

    let (code, output) = interrupt_and_wait(running);
    assert_eq!(code, Some(0), "a clean stop");
    assert!(output.contains("Dashboard stopped."));
}

#[test]
fn hostile_stored_text_is_escaped_in_the_served_page() {
    let scratch = Scratch::new();
    let db = scratch.seeded_db(HOSTILE, HOSTILE);
    let running = start(&db, &scratch.path("none.jsonl"));
    let page = get(running.port, "/");
    for live in ["<script", "<img", "onerror=alert(1)>"] {
        assert!(!page.contains(live), "unescaped {live} in the page");
    }
    assert!(page.contains("&lt;script&gt;alert(&#39;x&#39;)&lt;/script&gt;"));
    assert!(page.contains("&lt;img src=x onerror=alert(1)&gt;"));
}

#[test]
fn an_empty_database_and_a_missing_one_render_calmly_and_are_never_written() {
    let scratch = Scratch::new();

    let empty = scratch.path("empty.sqlite3");
    drop(open_database(&empty).unwrap());
    let before = fs::read(&empty).unwrap();
    let running = start(&empty, &scratch.path("none.jsonl"));
    let page = get(running.port, "/");
    assert!(page.starts_with("HTTP/1.1 200"));
    assert!(page.contains("No pinned claims in this database yet"));
    assert!(page.contains("No trace yet"));
    drop(running);
    assert_eq!(fs::read(&empty).unwrap(), before);

    let missing = scratch.path("missing.sqlite3");
    let running = start(&missing, &scratch.path("none.jsonl"));
    let page = get(running.port, "/");
    assert!(page.contains("No database found at missing.sqlite3"));
    drop(running);
    assert!(
        !missing.exists(),
        "the dashboard must never create a database"
    );
}

#[test]
fn there_is_no_way_to_ask_for_a_non_loopback_address() {
    let scratch = Scratch::new();
    for extra in [["--host", "0.0.0.0"], ["--bind", "0.0.0.0:8787"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_claimwatch"))
            .args(["dashboard", "--db", "a", "--trace", "t"])
            .args(extra)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{extra:?}");
    }
    drop(scratch);
}

#[test]
fn a_port_that_is_already_in_use_is_a_clean_failure() {
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let output = Command::new(env!("CARGO_BIN_EXE_claimwatch"))
        .args([
            "dashboard",
            "--db",
            "a",
            "--trace",
            "t",
            "--port",
            &port.to_string(),
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("Could not start the dashboard"));
}
