use claimwatch::compare::generate_demo;
use claimwatch::gemini::{GREETING, Gemini, Generation, SMOKE_GENERATION};
use claimwatch::hosted::{Failure, WireReply};
use std::{
    env,
    error::Error,
    io::Read,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

const CALLS_PER_MINUTE: u32 = 6;
const CALLS_PER_PROCESS: u32 = 60;
const HOSTED_SMOKE: Generation = Generation {
    timeout: Duration::from_secs(30),
    ..SMOKE_GENERATION
};

#[derive(Clone, Copy, Debug)]
enum Route {
    Smoke,
    Compare,
}

struct Budget {
    window_start: Instant,
    window_calls: u32,
    total_calls: u32,
}

impl Budget {
    fn reserve(&mut self, now: Instant) -> bool {
        if now.duration_since(self.window_start) >= Duration::from_secs(60) {
            self.window_start = now;
            self.window_calls = 0;
        }
        if self.window_calls >= CALLS_PER_MINUTE || self.total_calls >= CALLS_PER_PROCESS {
            return false;
        }
        self.window_calls += 1;
        self.total_calls += 1;
        true
    }
}

struct Service {
    gemini: Gemini,
    busy: AtomicBool,
    budget: Mutex<Budget>,
}

fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    let gemini = Gemini::from_env()?;
    let address = match env::var("PORT") {
        Ok(port) => format!("0.0.0.0:{}", port.parse::<u16>()?),
        Err(_) => "127.0.0.1:8080".into(),
    };
    let server = Server::http(&address)?;
    let service = Arc::new(Service {
        gemini,
        busy: AtomicBool::new(false),
        budget: Mutex::new(Budget {
            window_start: Instant::now(),
            window_calls: 0,
            total_calls: 0,
        }),
    });
    let start = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    eprintln!("ClaimWatch listening on {address}");

    for (number, mut request) in server.incoming_requests().enumerate() {
        let route = match (request.method(), request.url()) {
            (Method::Get, "/health") => {
                respond(request, 200, br#"{"status":"ok"}"#.to_vec());
                continue;
            }
            (Method::Post, "/smoke") => Route::Smoke,
            (Method::Post, "/compare") => Route::Compare,
            _ => {
                respond(request, 404, br#"{"error":"unknown_route"}"#.to_vec());
                continue;
            }
        };
        if request.body_length().is_some_and(|length| length != 0) {
            respond(
                request,
                400,
                br#"{"error":"request_body_not_allowed"}"#.to_vec(),
            );
            continue;
        }
        let id = format!("{start}-{number}");
        if service.busy.swap(true, Ordering::Acquire) {
            send_reply(
                request,
                id,
                service.gemini.model(),
                0,
                None,
                Some(Failure::Busy),
            );
            continue;
        }
        let service = Arc::clone(&service);
        thread::spawn(move || {
            let _guard = InFlight(&service.busy);
            // A reverse proxy can forward a bodyless POST with chunked framing.
            // Inspect at most one decoded byte and never pass it to Gemini.
            if !matches!(request.as_reader().take(1).read(&mut [0]), Ok(0)) {
                respond(
                    request,
                    400,
                    br#"{"error":"request_body_not_allowed"}"#.to_vec(),
                );
                return;
            }
            if !service
                .budget
                .lock()
                .expect("budget lock")
                .reserve(Instant::now())
            {
                send_reply(
                    request,
                    id,
                    service.gemini.model(),
                    0,
                    None,
                    Some(Failure::Limit),
                );
                return;
            }
            let started = Instant::now();
            let result = match route {
                Route::Smoke => service.gemini.generate(GREETING, HOSTED_SMOKE),
                Route::Compare => generate_demo(&service.gemini),
            };
            let model = service.gemini.model();
            match result {
                Ok(answer) => {
                    let ms = answer.elapsed.as_millis() as u64;
                    eprintln!(
                        "request_id={id} route={route:?} model={model} elapsed_ms={ms} upstream=ok"
                    );
                    send_reply(request, id, model, ms, answer.text, None);
                }
                Err(error) => {
                    let ms = started.elapsed().as_millis() as u64;
                    eprintln!(
                        "request_id={id} route={route:?} model={model} elapsed_ms={ms} upstream={error}"
                    );
                    send_reply(request, id, model, ms, None, Some(Failure::from(&error)));
                }
            }
        });
    }
    Ok(())
}

struct InFlight<'a>(&'a AtomicBool);

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn send_reply(
    request: Request,
    request_id: String,
    model: &str,
    elapsed_ms: u64,
    text: Option<String>,
    error: Option<Failure>,
) {
    let status = error.map_or(200, Failure::status);
    let reply = WireReply {
        request_id,
        model: model.into(),
        elapsed_ms,
        text,
        error,
    };
    respond(
        request,
        status,
        serde_json::to_vec(&reply).expect("wire reply is serializable"),
    );
}

fn respond(request: Request, status: u16, body: Vec<u8>) {
    let response = Response::from_data(body)
        .with_status_code(StatusCode(status))
        .with_header(
            Header::from_bytes("Content-Type", "application/json").expect("valid content type"),
        )
        .with_header(
            Header::from_bytes("Cache-Control", "no-store").expect("valid cache directive"),
        );
    if let Err(error) = request.respond(response) {
        eprintln!("Could not send hosted response ({})", error.kind());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_burst_and_total_calls() {
        let start = Instant::now();
        let mut budget = Budget {
            window_start: start,
            window_calls: 0,
            total_calls: 0,
        };
        for call in 0..CALLS_PER_PROCESS {
            let now = start + Duration::from_secs(u64::from(call / CALLS_PER_MINUTE) * 60);
            assert!(budget.reserve(now));
            if call % CALLS_PER_MINUTE == CALLS_PER_MINUTE - 1 {
                assert!(!budget.reserve(now));
            }
        }
        assert!(!budget.reserve(start + Duration::from_secs(3600)));
    }
}
