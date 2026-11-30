//! A read-only local dashboard: one web page over the database and the trace.
//!
//! It binds to `127.0.0.1` only. It opens SQLite read-only, so it cannot change
//! data, and it has no forms, buttons, scripts, or key handling. Every stored
//! string is HTML-escaped. There are no external scripts, fonts, or images,
//! and a strict Content-Security-Policy backs that up. A request whose `Host`
//! header is not the loopback address is refused, which blocks DNS rebinding.

use crate::watch::clock;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

/// The page reloads itself this often.
pub const REFRESH_SECONDS: u32 = 5;
const RECENT_TICKS: usize = 20;
const TRACE_TAIL_BYTES: u64 = 512 * 1024;
const POLL: Duration = Duration::from_millis(250);
/// Results that mean a check completed, as opposed to failing.
const SUCCESS_RESULTS: [&str; 4] = [
    "created_with_edit",
    "created_review_request",
    "existing",
    "no_newer_version",
];
const ARXIV_ABS: &str = "https://arxiv.org/abs/";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinView {
    pub claim_id: String,
    pub draft_name: String,
    pub draft_line: u32,
    pub sentence: String,
    pub paper_id: String,
    pub baseline_version: u32,
    pub baseline_url: String,
    pub baseline_quote: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemView {
    pub claim_id: String,
    pub baseline_version: u32,
    pub candidate_version: u32,
    pub baseline_url: String,
    pub baseline_quote: String,
    pub candidate_url: String,
    pub candidate_quote: String,
    pub reason: String,
    pub suggested_edit: Option<String>,
    pub state: String,
    pub evidence: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TickView {
    pub tick: u64,
    pub at: u64,
    pub result: String,
    pub evidence: String,
    pub provider_mode: String,
    pub provider_route: String,
    pub fetch: String,
    pub note: Option<String>,
    pub request_id: Option<String>,
}

#[derive(Debug, Default)]
pub struct Snapshot {
    pub pins: Vec<PinView>,
    pub items: Vec<ItemView>,
    /// Newest first.
    pub ticks: Vec<TickView>,
    pub last_success: Option<TickView>,
    /// Why a part of the page is empty, in plain words.
    pub database_message: Option<String>,
    pub trace_message: Option<String>,
    pub skipped_trace_lines: usize,
}

/// Escapes text for HTML and drops characters that can disguise it: control
/// characters (except newline and tab) and bidirectional overrides.
pub fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' => {}
            c => out.push(c),
        }
    }
    out
}

/// The base name of a stored path, so a screenshot never shows a local folder.
fn base_name(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned()
}

/// Reads the database read-only and the trace tail. Never writes, never creates.
pub fn load_snapshot(db_path: &Path, trace_path: &Path) -> Snapshot {
    let mut snapshot = Snapshot::default();
    match open_read_only(db_path) {
        Ok(db) => read_database(&db, &mut snapshot),
        Err(message) => snapshot.database_message = Some(message),
    }
    read_trace(trace_path, &mut snapshot);
    snapshot
}

fn open_read_only(path: &Path) -> Result<Connection, String> {
    if !path.is_file() {
        return Err(format!(
            "No database found at {}. Seed one with the pin_demo example.",
            base_name(&path.to_string_lossy())
        ));
    }
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|_| "The database could not be opened read-only.".to_owned())?;
    let _ = db.busy_timeout(Duration::from_secs(2));
    Ok(db)
}

fn read_database(db: &Connection, snapshot: &mut Snapshot) {
    let pins = db.prepare(
        "SELECT claim_id, draft_path, draft_line, sentence, paper_id, baseline_version,
                baseline_url, baseline_excerpt FROM pins ORDER BY claim_id",
    );
    match pins.and_then(|mut statement| {
        statement
            .query_map([], |row| {
                Ok(PinView {
                    claim_id: row.get(0)?,
                    draft_name: base_name(&row.get::<_, String>(1)?),
                    draft_line: row.get(2)?,
                    sentence: row.get(3)?,
                    paper_id: row.get(4)?,
                    baseline_version: row.get(5)?,
                    baseline_url: row.get(6)?,
                    baseline_quote: row.get(7)?,
                })
            })
            .and_then(|rows| rows.collect::<Result<Vec<_>, _>>())
    }) {
        Ok(pins) => snapshot.pins = pins,
        Err(_) => {
            snapshot.database_message =
                Some("This database has no pinned claims table yet.".to_owned());
            return;
        }
    }
    // Databases from before evidence labels have no `evidence` column.
    let has_evidence = db
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('review_items') WHERE name = 'evidence'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .map(|count| count > 0)
        .unwrap_or(false);
    let evidence_column = if has_evidence { "evidence" } else { "'cached'" };
    let sql = format!(
        "SELECT claim_id, baseline_version, candidate_version, baseline_url, baseline_quote,
                candidate_url, candidate_quote, reason, suggested_edit, state, {evidence_column}
         FROM review_items ORDER BY claim_id, candidate_version"
    );
    // A pin-only database has no review table. That just means no items yet.
    if let Ok(mut statement) = db.prepare(&sql)
        && let Ok(rows) = statement.query_map([], |row| {
            Ok(ItemView {
                claim_id: row.get(0)?,
                baseline_version: row.get(1)?,
                candidate_version: row.get(2)?,
                baseline_url: row.get(3)?,
                baseline_quote: row.get(4)?,
                candidate_url: row.get(5)?,
                candidate_quote: row.get(6)?,
                reason: row.get(7)?,
                suggested_edit: row.get(8)?,
                state: row.get(9)?,
                evidence: row.get(10)?,
            })
        })
    {
        snapshot.items = rows.filter_map(Result::ok).collect();
    }
}

fn read_trace(path: &Path, snapshot: &mut Snapshot) {
    let Ok(mut file) = File::open(path) else {
        snapshot.trace_message =
            Some("No trace yet. Run a watch with --trace to create one.".into());
        return;
    };
    let length = file.metadata().map_or(0, |meta| meta.len());
    let start = length.saturating_sub(TRACE_TAIL_BYTES);
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(start)).is_err()
        || file.take(TRACE_TAIL_BYTES).read_to_end(&mut bytes).is_err()
    {
        snapshot.trace_message = Some("The trace could not be read.".into());
        return;
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<&str> = text.lines().collect();
    if start > 0 && !lines.is_empty() {
        lines.remove(0); // the first line of a tail is usually cut off
    }
    let mut ticks = Vec::new();
    for line in lines.into_iter().filter(|line| !line.trim().is_empty()) {
        match serde_json::from_str::<Value>(line) {
            Ok(record) if record["event"] == "tick" => ticks.push(tick_view(&record)),
            Ok(_) => {}
            Err(_) => snapshot.skipped_trace_lines += 1,
        }
    }
    if ticks.is_empty() {
        snapshot.trace_message = Some("The trace has no ticks yet.".into());
    }
    ticks.reverse();
    snapshot.last_success = ticks
        .iter()
        .find(|tick| SUCCESS_RESULTS.contains(&tick.result.as_str()))
        .cloned();
    ticks.truncate(RECENT_TICKS);
    snapshot.ticks = ticks;
}

fn text_of(value: &Value) -> String {
    value.as_str().unwrap_or("").to_owned()
}

fn tick_view(record: &Value) -> TickView {
    let fetch = &record["fetch"];
    let fetch_text = match fetch["result"].as_str() {
        Some("ok") => format!("fetched v{}", fetch["version"].as_u64().unwrap_or(0)),
        Some("no_newer_version") => format!("latest v{}", fetch["latest"].as_u64().unwrap_or(0)),
        Some("failed") => format!("failed: {}", text_of(&fetch["category"])),
        _ => "not attempted".to_owned(),
    };
    TickView {
        tick: record["tick"].as_u64().unwrap_or(0),
        at: record["at"].as_u64().unwrap_or(0),
        result: text_of(&record["result"]),
        evidence: text_of(&record["evidence"]),
        provider_mode: text_of(&record["provider"]["mode"]),
        provider_route: text_of(&record["provider"]["route"]),
        fetch: fetch_text,
        note: record["evidence_note"].as_str().map(str::to_owned),
        request_id: record["request_id"].as_str().map(str::to_owned),
    }
}

/// `YYYY-MM-DD HH:MM:SSZ` in UTC.
pub fn datetime(at: u64) -> String {
    let days = (at / 86_400) as i64;
    // Civil date from a day count (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_part = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_part + 2) / 5 + 1;
    let month = if month_part < 10 {
        month_part + 3
    } else {
        month_part - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {}", clock(at))
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// A source link, but only for real arXiv abstract pages. Anything else is plain text.
fn link(url: &str, label: &str) -> String {
    let safe = url.starts_with(ARXIV_ABS)
        && url[ARXIV_ABS.len()..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'/');
    if safe {
        format!(
            "<a href=\"{}\" rel=\"noopener noreferrer\">{}</a>",
            escape_html(url),
            escape_html(label)
        )
    } else {
        escape_html(label)
    }
}

fn badge(kind: &str, text: &str) -> String {
    let class = match kind {
        "live" => "live",
        "replay" => "replay",
        "mocked" => "replay",
        "cached" => "cached",
        "open" => "open",
        "accepted" => "ok",
        "rejected" => "bad",
        _ => "plain",
    };
    format!("<span class=\"badge {class}\">{}</span>", escape_html(text))
}

fn result_badge(result: &str) -> String {
    let class = if SUCCESS_RESULTS.contains(&result) {
        "ok"
    } else if result.is_empty() {
        "plain"
    } else {
        "bad"
    };
    format!(
        "<span class=\"badge {class}\">{}</span>",
        escape_html(result)
    )
}

const STYLE: &str = "\
:root{color-scheme:light dark;--bg:#f6f7f9;--card:#fff;--ink:#17202a;--muted:#5b6670;--line:#dfe3e8;--live:#0b7a4b;--live-bg:#dff5ea;--cached:#1f5fa8;--cached-bg:#e1ecfa;--replay:#8a5a00;--replay-bg:#fdf0d5;--ok:#0b7a4b;--ok-bg:#dff5ea;--bad:#a12a2a;--bad-bg:#fbe3e3;--plain-bg:#eceff3}\
@media (prefers-color-scheme:dark){:root{--bg:#12161b;--card:#1a2027;--ink:#e8ecf0;--muted:#9aa5b1;--line:#2c353f;--live:#5fd3a0;--live-bg:#143a2b;--cached:#8bb8f0;--cached-bg:#172c47;--replay:#f0c36a;--replay-bg:#3d2f10;--ok:#5fd3a0;--ok-bg:#143a2b;--bad:#f09a9a;--bad-bg:#431c1c;--plain-bg:#262e37}}\
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--ink);font:16px/1.55 system-ui,-apple-system,'Segoe UI',Roboto,sans-serif}\
main{max-width:980px;margin:0 auto;padding:24px 16px 48px}h1{font-size:1.5rem;margin:0}h2{font-size:1.15rem;margin:32px 0 12px}h3{font-size:1rem;margin:0 0 6px}\
.top{display:flex;flex-wrap:wrap;align-items:center;gap:8px 16px;justify-content:space-between}.muted{color:var(--muted);font-size:.9rem}\
.card{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:16px 18px;margin:12px 0}\
.badge{display:inline-block;padding:1px 9px;border-radius:999px;font-size:.8rem;font-weight:600;margin-right:6px;background:var(--plain-bg)}\
.live{background:var(--live-bg);color:var(--live)}.cached{background:var(--cached-bg);color:var(--cached)}.replay{background:var(--replay-bg);color:var(--replay)}.ok{background:var(--ok-bg);color:var(--ok)}.bad{background:var(--bad-bg);color:var(--bad)}.open{background:var(--cached-bg);color:var(--cached)}\
blockquote{margin:6px 0;padding:8px 12px;border-left:4px solid var(--line);background:var(--plain-bg);border-radius:0 8px 8px 0;overflow-wrap:anywhere;white-space:pre-wrap}\
.cols{display:grid;grid-template-columns:1fr 1fr;gap:12px}@media (max-width:700px){.cols{grid-template-columns:1fr}}\
.scroll{overflow-x:auto}table{width:100%;min-width:700px;border-collapse:collapse;font-size:.9rem}th,td{text-align:left;padding:6px 8px;border-bottom:1px solid var(--line);vertical-align:top;white-space:nowrap}td.wrap{white-space:normal;overflow-wrap:anywhere;min-width:11rem}th{color:var(--muted);font-weight:600}\
a{color:var(--cached)}code{font-family:ui-monospace,Menlo,Consolas,monospace;font-size:.9em}.edit{border-left-color:var(--ok)}.review{border-left-color:var(--replay)}";

fn render_tick_row(tick: &TickView) -> String {
    let mut detail = escape_html(&tick.fetch);
    if let Some(note) = &tick.note {
        detail.push_str(&format!(
            "<br><span class=\"muted\">{}</span>",
            escape_html(note)
        ));
    }
    let provider = if tick.provider_route.is_empty() {
        tick.provider_mode.clone()
    } else {
        format!("{} · {}", tick.provider_mode, tick.provider_route)
    };
    format!(
        "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td class=\"wrap\">{}</td><td><code>{}</code></td></tr>",
        escape_html(&datetime(tick.at)),
        tick.tick,
        result_badge(&tick.result),
        badge(&tick.evidence, &tick.evidence),
        badge(&tick.provider_mode, &provider),
        detail,
        escape_html(tick.request_id.as_deref().unwrap_or("-")),
    )
}

fn render_item(item: &ItemView) -> String {
    let outcome = match &item.suggested_edit {
        Some(edit) => format!(
            "<h3>Suggested edit</h3><blockquote class=\"edit\">{}</blockquote>",
            escape_html(edit)
        ),
        None => "<h3>No suggested edit: human review requested</h3>".to_owned(),
    };
    format!(
        "<div class=\"card\"><h3>v{} to v{} {} {}</h3>\
         <div class=\"cols\"><div><div class=\"muted\">Old quote ({})</div><blockquote>{}</blockquote></div>\
         <div><div class=\"muted\">New quote ({})</div><blockquote>{}</blockquote></div></div>\
         {outcome}<h3>Reason</h3><blockquote class=\"review\">{}</blockquote></div>",
        item.baseline_version,
        item.candidate_version,
        badge(&item.state, &format!("review: {}", item.state)),
        badge(&item.evidence, &format!("evidence: {}", item.evidence)),
        link(
            &item.baseline_url,
            &format!("v{} source", item.baseline_version)
        ),
        escape_html(&item.baseline_quote),
        link(
            &item.candidate_url,
            &format!("v{} source", item.candidate_version)
        ),
        escape_html(&item.candidate_quote),
        escape_html(&item.reason),
    )
}

fn render_pin(pin: &PinView, items: &[&ItemView]) -> String {
    let mut html = format!(
        "<div class=\"card\"><h2 style=\"margin-top:0\"><code>{}</code></h2>\
         <div class=\"muted\">Draft {} line {} &middot; arXiv {} baseline v{}</div>\
         <h3 style=\"margin-top:12px\">Pinned sentence</h3><blockquote>{}</blockquote>",
        escape_html(&pin.claim_id),
        escape_html(&pin.draft_name),
        pin.draft_line,
        link(&format!("{ARXIV_ABS}{}", pin.paper_id), &pin.paper_id),
        pin.baseline_version,
        escape_html(&pin.sentence),
    );
    if items.is_empty() {
        html.push_str("<p class=\"muted\">No review item yet for this claim.</p>");
    }
    for item in items {
        html.push_str(&render_item(item));
    }
    html.push_str("</div>");
    html
}

/// Renders the whole page. Every stored string passes through [`escape_html`].
pub fn render(snapshot: &Snapshot, now: u64) -> String {
    let mut body = String::new();
    body.push_str(&format!(
        "<div class=\"top\"><h1>ClaimWatch</h1><div>{} {}</div></div>\
         <p class=\"muted\">Updated {} &middot; refreshes every {REFRESH_SECONDS} s &middot; this page only reads, and it never changes data.</p>",
        badge("plain", "read-only"),
        badge("plain", "local only"),
        escape_html(&datetime(now)),
    ));

    body.push_str("<h2>Pinned claims and review items</h2>");
    if let Some(message) = &snapshot.database_message {
        body.push_str(&format!(
            "<div class=\"card\"><p>{}</p></div>",
            escape_html(message)
        ));
    }
    if snapshot.pins.is_empty() && snapshot.database_message.is_none() {
        body.push_str(
            "<div class=\"card\"><p>No pinned claims in this database yet. Seed one with the pin_demo example.</p></div>",
        );
    }
    for pin in &snapshot.pins {
        let items: Vec<&ItemView> = snapshot
            .items
            .iter()
            .filter(|item| item.claim_id == pin.claim_id)
            .collect();
        body.push_str(&render_pin(pin, &items));
    }

    body.push_str("<h2>Last successful check</h2><div class=\"card\">");
    match &snapshot.last_success {
        Some(tick) => body.push_str(&format!(
            "<p>Tick {} at {}: {} with {} evidence from a {} provider.</p>",
            tick.tick,
            escape_html(&datetime(tick.at)),
            result_badge(&tick.result),
            badge(&tick.evidence, &tick.evidence),
            badge(&tick.provider_mode, &tick.provider_mode),
        )),
        None => body.push_str("<p class=\"muted\">No successful check in the trace yet.</p>"),
    }
    body.push_str("</div><h2>Recent ticks</h2>");
    if let Some(message) = &snapshot.trace_message {
        body.push_str(&format!(
            "<div class=\"card\"><p class=\"muted\">{}</p></div>",
            escape_html(message)
        ));
    }
    if !snapshot.ticks.is_empty() {
        body.push_str(
            "<div class=\"card scroll\"><table><thead><tr><th>Time (UTC)</th><th>Tick</th><th>Result</th><th>Evidence</th><th>Provider</th><th>Fetch</th><th>Request</th></tr></thead><tbody>",
        );
        for tick in &snapshot.ticks {
            body.push_str(&render_tick_row(tick));
        }
        body.push_str("</tbody></table></div>");
    }
    if snapshot.skipped_trace_lines > 0 {
        body.push_str(&format!(
            "<p class=\"muted\">{} unreadable trace line(s) were skipped.</p>",
            snapshot.skipped_trace_lines
        ));
    }
    body.push_str(
        "<p class=\"muted\">Labels: <b>live</b> evidence was fetched from arXiv this tick, <b>cached</b> came from the saved excerpt, and <b>replay</b> means the model answer came from a recording, not a live call.</p>",
    );

    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <meta http-equiv=\"refresh\" content=\"{REFRESH_SECONDS}\">\
         <title>ClaimWatch dashboard</title><style>{STYLE}</style></head><body><main>{body}</main></body></html>"
    )
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("a valid static header")
}

/// The local-only server. It never binds to anything but the loopback address.
pub struct Dashboard {
    server: Server,
    db: PathBuf,
    trace: PathBuf,
    port: u16,
}

impl Dashboard {
    /// Binds `127.0.0.1:<port>`. Port 0 picks a free one.
    pub fn bind(db: &Path, trace: &Path, port: u16) -> Result<Self, String> {
        let server = Server::http(("127.0.0.1", port)).map_err(|error| {
            format!("Could not start the dashboard on 127.0.0.1:{port} ({error}).")
        })?;
        let port = server
            .server_addr()
            .to_ip()
            .map(|address: SocketAddr| address.port())
            .ok_or("The dashboard did not get a network address.")?;
        Ok(Self {
            server,
            db: db.to_path_buf(),
            trace: trace.to_path_buf(),
            port,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Serves until `stop` is set. Polls so a Ctrl+C is noticed quickly.
    pub fn serve_until(&self, stop: &AtomicBool) {
        while !stop.load(Ordering::SeqCst) {
            match self.server.recv_timeout(POLL) {
                Ok(Some(request)) => self.handle(request),
                Ok(None) => {}
                Err(_) => break,
            }
        }
    }

    fn host_allowed(&self, request: &Request) -> bool {
        let allowed = [
            format!("127.0.0.1:{}", self.port),
            format!("localhost:{}", self.port),
        ];
        request
            .headers()
            .iter()
            .find(|header| header.field.equiv("Host"))
            .is_some_and(|header| allowed.iter().any(|host| host == header.value.as_str()))
    }

    fn handle(&self, request: Request) {
        let path = request.url().split('?').next().unwrap_or("/").to_owned();
        let (status, body, content_type) = if !self.host_allowed(&request) {
            (
                403,
                "Forbidden: this page answers only on 127.0.0.1.".to_owned(),
                "text/plain; charset=utf-8",
            )
        } else if request.method() != &Method::Get {
            (
                405,
                "Method not allowed: this dashboard is read-only.".to_owned(),
                "text/plain; charset=utf-8",
            )
        } else if path != "/" {
            (404, "Not found.".to_owned(), "text/plain; charset=utf-8")
        } else {
            let snapshot = load_snapshot(&self.db, &self.trace);
            (
                200,
                render(&snapshot, now_secs()),
                "text/html; charset=utf-8",
            )
        };
        let mut response = Response::from_string(body)
            .with_status_code(StatusCode(status))
            .with_header(header("Content-Type", content_type))
            .with_header(header("Cache-Control", "no-store"))
            .with_header(header("X-Content-Type-Options", "nosniff"))
            .with_header(header("Referrer-Policy", "no-referrer"))
            .with_header(header(
                "Content-Security-Policy",
                "default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
            ));
        if status == 405 {
            response = response.with_header(header("Allow", "GET"));
        }
        let _ = request.respond(response);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review::tests::{Workspace, candidate, good_answer, reply};
    use crate::review::{check_with, open_database};
    use std::fs;
    use std::io::Write;

    const HOSTILE: &str =
        "<script>alert(1)</script>\"><img src=x onerror=alert(1)>&amp;'\u{202E}evil";

    fn seeded() -> Workspace {
        let space = Workspace::new();
        check_with(&mut space.db(), "k2-18b-max-hhe", candidate(), |_| {
            reply(&good_answer())
        })
        .unwrap();
        space
    }

    fn write_trace(dir: &Path, lines: &[String]) -> PathBuf {
        let path = dir.join("trace.jsonl");
        fs::write(&path, lines.join("\n") + "\n").unwrap();
        path
    }

    fn tick(n: u64, at: u64, result: &str, evidence: &str, mode: &str) -> String {
        serde_json::json!({
            "event": "tick", "tick": n, "at": at, "result": result, "evidence": evidence,
            "provider": {"mode": mode, "route": "relay"},
            "fetch": {"result": "ok", "version": 2}, "evidence_note": null, "request_id": "r-1"
        })
        .to_string()
    }

    fn dir_of(space: &Workspace) -> PathBuf {
        space.db_path.parent().unwrap().to_path_buf()
    }

    #[test]
    fn escaping_neutralises_markup_and_drops_disguising_characters() {
        let escaped = escape_html(HOSTILE);
        assert!(!escaped.contains('<') && !escaped.contains('>') && !escaped.contains('"'));
        assert!(escaped.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(
            escaped.contains("onerror=alert(1)"),
            "text stays, only inert"
        );
        assert!(escaped.contains("&amp;amp;") && escaped.contains("&#39;"));
        assert!(
            !escaped.contains('\u{202E}'),
            "bidirectional override is dropped"
        );
        assert_eq!(escape_html("a\u{0}b\u{1b}c\n\td"), "abc\n\td");
        assert_eq!(escape_html("naïve ×"), "naïve ×");
    }

    #[test]
    fn a_page_built_from_hostile_stored_text_has_no_live_markup() {
        let snapshot = Snapshot {
            pins: vec![PinView {
                claim_id: HOSTILE.into(),
                draft_name: HOSTILE.into(),
                draft_line: 1,
                sentence: HOSTILE.into(),
                paper_id: HOSTILE.into(),
                baseline_version: 1,
                baseline_url: "javascript:alert(1)".into(),
                baseline_quote: HOSTILE.into(),
            }],
            items: vec![ItemView {
                claim_id: HOSTILE.into(),
                baseline_version: 1,
                candidate_version: 2,
                baseline_url: "https://evil.example/abs/2609.04318v1".into(),
                baseline_quote: HOSTILE.into(),
                candidate_url: "https://arxiv.org/abs/2609.04318v2\"><script>".into(),
                candidate_quote: HOSTILE.into(),
                reason: HOSTILE.into(),
                suggested_edit: Some(HOSTILE.into()),
                state: HOSTILE.into(),
                evidence: HOSTILE.into(),
            }],
            ticks: vec![TickView {
                tick: 1,
                at: 0,
                result: HOSTILE.into(),
                evidence: HOSTILE.into(),
                provider_mode: HOSTILE.into(),
                provider_route: HOSTILE.into(),
                fetch: HOSTILE.into(),
                note: Some(HOSTILE.into()),
                request_id: Some(HOSTILE.into()),
            }],
            last_success: None,
            database_message: Some(HOSTILE.into()),
            trace_message: Some(HOSTILE.into()),
            skipped_trace_lines: 0,
        };
        let page = render(&snapshot, 1_700_000_000);
        for forbidden in [
            "<script",
            "<img",
            "onerror=\"",
            "<form",
            "<button",
            "<input",
            "<iframe",
            "javascript:",
            "https://evil.example",
        ] {
            assert!(!page.contains(forbidden), "page contains {forbidden}");
        }
        assert!(page.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(!page.contains('\u{202E}'));
        // A malformed or off-site source URL is shown as text, never as a link.
        // Every URL here is hostile, off-site, or malformed, so none becomes a link.
        // (Real arXiv links are checked in the seeded-page test.)
        assert_eq!(
            page.matches("<a href=").count(),
            0,
            "no hostile, off-site, or malformed URL may become a link"
        );
    }

    #[test]
    fn the_page_is_self_contained_read_only_and_refreshes_itself() {
        let space = seeded();
        let page = render(
            &load_snapshot(&space.db_path, &dir_of(&space).join("none.jsonl")),
            1_700_000_000,
        );
        assert!(page.contains("<meta http-equiv=\"refresh\" content=\"5\">"));
        for forbidden in [
            "<script", "<form", "<button", "<input", "src=", "@import", "url(", "<link", "<iframe",
            "<object", "<embed",
        ] {
            assert!(!page.contains(forbidden), "page contains {forbidden}");
        }
        // The only absolute URLs are links to arXiv abstract pages.
        for part in page.split("http").skip(1) {
            assert!(
                part.starts_with("s://arxiv.org/abs/") || part.starts_with("-equiv="),
                "unexpected URL: http{}",
                &part[..part.len().min(40)]
            );
        }
    }

    #[test]
    fn it_shows_the_claim_both_quotes_sources_edit_state_and_evidence() {
        let space = seeded();
        let page = render(
            &load_snapshot(&space.db_path, &dir_of(&space).join("none.jsonl")),
            1_700_000_000,
        );
        assert!(page.contains("Composition gradients can increase K2-18 b&#39;s maximum hydrogen-helium mass fraction by up to a factor of five."));
        assert!(page.contains("Old quote") && page.contains("New quote"));
        assert!(page.contains("factor of five for K2-18 b"), "the old quote");
        assert!(
            page.contains("about three at a 1 bar temperature of 300 K"),
            "the new quote"
        );
        assert!(page.contains("href=\"https://arxiv.org/abs/2609.04318v1\""));
        assert!(page.contains("href=\"https://arxiv.org/abs/2609.04318v2\""));
        assert!(page.contains("Suggested edit") && page.contains("about 3× at 300 K"));
        assert!(page.contains("review: open") && page.contains("evidence: cached"));
        assert!(
            page.contains("draft.md"),
            "the file name, not a local folder"
        );
        assert!(!page.contains(&dir_of(&space).to_string_lossy().to_string()));
    }

    #[test]
    fn a_review_request_shows_its_reason_instead_of_an_edit() {
        let space = Workspace::new();
        check_with(&mut space.db(), "k2-18b-max-hhe", candidate(), |_| {
            reply("not JSON")
        })
        .unwrap();
        let page = render(
            &load_snapshot(&space.db_path, &dir_of(&space).join("none.jsonl")),
            0,
        );
        assert!(page.contains("No suggested edit: human review requested"));
        assert!(page.contains("not valid comparison JSON"));
    }

    #[test]
    fn an_empty_database_a_missing_one_and_a_pin_only_one_all_render_calmly() {
        let dir = std::env::temp_dir().join(format!("claimwatch-dash-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let none = dir.join("none.jsonl");

        // Empty: the tables exist and hold no rows.
        let empty_path = dir.join("empty.sqlite3");
        drop(open_database(&empty_path).unwrap());
        let page = render(&load_snapshot(&empty_path, &none), 0);
        assert!(page.contains("No pinned claims in this database yet"));
        assert!(page.contains("No successful check in the trace yet"));
        assert!(page.contains("No trace yet"));

        // Missing: it says so and does NOT create the file.
        let missing = dir.join("missing.sqlite3");
        let page = render(&load_snapshot(&missing, &none), 0);
        assert!(page.contains("No database found at missing.sqlite3"));
        assert!(
            !missing.exists(),
            "the dashboard must never create the database"
        );

        // Pin-only: no review table at all.
        let pin_only = dir.join("pin-only.sqlite3");
        {
            let mut db = crate::pin::open_database(&pin_only).unwrap();
            let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/claimwatch");
            let baseline = crate::pin::load_source(&fixtures.join("arxiv-v1.json")).unwrap();
            crate::pin::save_pin(&mut db, "c1", &fixtures.join("draft.md"), 1, baseline).unwrap();
        }
        let page = render(&load_snapshot(&pin_only, &none), 0);
        assert!(page.contains("No review item yet for this claim"));

        // Not a database at all.
        let junk = dir.join("junk.sqlite3");
        fs::write(&junk, b"this is not sqlite").unwrap();
        let page = render(&load_snapshot(&junk, &none), 0);
        assert!(page.contains("ClaimWatch"), "still renders a page");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_database_from_before_evidence_labels_still_renders_as_cached() {
        let space = seeded();
        {
            let db = rusqlite::Connection::open(&space.db_path).unwrap();
            db.execute_batch(
                "CREATE TABLE old_items AS SELECT id, claim_id, paper_id, sentence, draft_path, draft_line,
                    baseline_version, candidate_version, baseline_url, baseline_quote, baseline_sha256,
                    candidate_url, candidate_quote, reason, suggested_edit, state FROM review_items;
                 DROP TABLE review_items; ALTER TABLE old_items RENAME TO review_items;",
            )
            .unwrap();
        }
        let page = render(
            &load_snapshot(&space.db_path, &dir_of(&space).join("none.jsonl")),
            0,
        );
        assert!(page.contains("evidence: cached"));
    }

    #[test]
    fn loading_a_snapshot_never_changes_the_database_file() {
        let space = seeded();
        let read = || {
            (
                fs::read(&space.db_path).unwrap(),
                fs::metadata(&space.db_path).unwrap().modified().unwrap(),
            )
        };
        let before = read();
        for _ in 0..3 {
            let _ = load_snapshot(&space.db_path, &dir_of(&space).join("none.jsonl"));
        }
        assert_eq!(read(), before);
        let leftovers: Vec<String> = fs::read_dir(dir_of(&space))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with("-journal") || name.ends_with("-wal"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        // And the connection it uses really is read-only.
        let db = open_read_only(&space.db_path).unwrap();
        assert!(db.execute("DELETE FROM review_items", []).is_err());
    }

    #[test]
    fn recent_ticks_carry_live_replay_and_cached_labels_and_the_last_success() {
        let space = Workspace::new();
        let trace = write_trace(
            &dir_of(&space),
            &[
                r#"{"event":"start","at":1}"#.into(),
                tick(1, 1_700_000_000, "created_with_edit", "live", "replay"),
                "this line is not json".into(),
                tick(2, 1_700_000_010, "existing", "cached", "live"),
                tick(3, 1_700_000_020, "provider_failure", "cached", "live"),
                r#"{"event":"stop","at":2}"#.into(),
            ],
        );
        let snapshot = load_snapshot(&space.db_path, &trace);
        assert_eq!(snapshot.ticks.len(), 3);
        assert_eq!(snapshot.ticks[0].tick, 3, "newest first");
        assert_eq!(snapshot.skipped_trace_lines, 1);
        let last = snapshot.last_success.clone().unwrap();
        assert_eq!(
            (last.tick, last.result.as_str()),
            (2, "existing"),
            "a failure is not a success"
        );
        let page = render(&snapshot, 1_700_000_100);
        assert!(page.contains("<span class=\"badge live\">live</span>"));
        assert!(page.contains("<span class=\"badge cached\">cached</span>"));
        assert!(page.contains("<span class=\"badge replay\">replay · relay</span>"));
        assert!(page.contains("2023-11-14 22:13:20Z"));
        assert!(page.contains("1 unreadable trace line(s) were skipped"));
    }

    #[test]
    fn only_the_recent_ticks_of_a_long_trace_are_shown() {
        let space = Workspace::new();
        let lines: Vec<String> = (1..=60)
            .map(|n| tick(n, 1_700_000_000 + n, "existing", "cached", "live"))
            .collect();
        let trace = write_trace(&dir_of(&space), &lines);
        let snapshot = load_snapshot(&space.db_path, &trace);
        assert_eq!(snapshot.ticks.len(), RECENT_TICKS);
        assert_eq!(snapshot.ticks[0].tick, 60);
    }

    #[test]
    fn dates_are_correct_utc() {
        assert_eq!(datetime(0), "1970-01-01 00:00:00Z");
        assert_eq!(datetime(951_782_400), "2000-02-29 00:00:00Z");
        // Checked independently with Python's datetime.
        assert_eq!(datetime(1_796_000_000), "2026-11-30 00:53:20Z");
        assert_eq!(datetime(1_700_000_020), "2023-11-14 22:13:40Z");
    }

    #[test]
    fn the_server_binds_loopback_serves_get_only_and_checks_the_host() {
        let space = seeded();
        let dashboard =
            Dashboard::bind(&space.db_path, &dir_of(&space).join("none.jsonl"), 0).unwrap();
        let port = dashboard.port();
        assert!(port > 0);
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&stop);
        let worker = std::thread::spawn(move || dashboard.serve_until(&flag));
        let ask = |request: String| -> String {
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            stream.write_all(request.as_bytes()).unwrap();
            let mut reply = String::new();
            stream.read_to_string(&mut reply).unwrap();
            reply
        };
        let get = |path: &str, host: &str| {
            ask(format!(
                "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
            ))
        };
        let own = format!("127.0.0.1:{port}");

        let page = get("/", &own);
        assert!(page.starts_with("HTTP/1.1 200"), "{page}");
        assert!(page.contains("Content-Security-Policy: default-src 'none'"));
        assert!(page.to_lowercase().contains("cache-control: no-store"));
        assert!(page.contains("Composition gradients"));
        assert!(get("/?x=1", &own).starts_with("HTTP/1.1 200"));
        assert!(get("/other", &own).starts_with("HTTP/1.1 404"));
        assert!(
            get("/", "evil.example").starts_with("HTTP/1.1 403"),
            "a foreign Host is refused"
        );
        assert!(get("/", &format!("localhost:{port}")).starts_with("HTTP/1.1 200"));
        let post = ask(format!(
            "POST / HTTP/1.1\r\nHost: {own}\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc"
        ));
        assert!(
            post.starts_with("HTTP/1.1 405") && post.contains("Allow: GET"),
            "{post}"
        );
        stop.store(true, Ordering::SeqCst);
        worker.join().unwrap();
    }
}
