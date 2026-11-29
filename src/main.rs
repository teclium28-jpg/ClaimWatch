use reqwest::blocking::{Client, ClientBuilder, Request};
use reqwest::header::HeaderValue;
use reqwest::{StatusCode, redirect, retry};
use serde_json::{Value, json};
use std::env;
use std::process::ExitCode;
use std::time::{Duration, Instant};

const HELP: &str = "Usage: claimwatch [--help | smoke]\n\nCommands:\n  smoke    Verify that Gemini returns a text response.";
const GEMINI_API: &str = "https://generativelanguage.googleapis.com/v1beta/models";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

type Reply = (StatusCode, Vec<u8>);

fn main() -> ExitCode {
    let args = env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned());
    match run(args, |name| env::var(name).ok(), send_request) {
        Ok(output) => {
            println!("{output}");
            ExitCode::SUCCESS
        }
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::FAILURE
        }
    }
}

fn run(
    mut args: impl Iterator<Item = String>,
    read_env: impl Fn(&str) -> Option<String>,
    send: impl FnOnce(&Client, Request) -> Result<Reply, String>,
) -> Result<String, String> {
    match (args.next().as_deref(), args.next()) {
        (Some("--help"), None) => return Ok(HELP.into()),
        (Some("smoke"), None) => {}
        _ => return Err("Expected --help or smoke. Run claimwatch --help for usage.".into()),
    }

    let key = required_env(&read_env, "GEMINI_API_KEY")?;
    let model = required_env(&read_env, "GEMINI_MODEL")?;
    let mut key = HeaderValue::from_str(key.trim()).map_err(
        |_| "GEMINI_API_KEY contains invalid characters. Set it to your Gemini API key.",
    )?;
    key.set_sensitive(true);
    let model = model.trim();
    let model_id = model.strip_prefix("models/").unwrap_or(model);
    if model_id.is_empty()
        || !model_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err("Set GEMINI_MODEL to a valid Gemini model ID.".into());
    }

    let client = client_builder()
        .build()
        .map_err(|_| "Could not initialize the HTTPS client.")?;
    let request = build_request(&client, model_id, key)?;
    let start = Instant::now();
    let (status, body) = send(&client, request)?;
    validate_reply(status, &body)?;
    Ok(format!(
        "GEMINI_OK model={model} elapsed_ms={}",
        start.elapsed().as_millis()
    ))
}

fn required_env(read_env: impl Fn(&str) -> Option<String>, name: &str) -> Result<String, String> {
    read_env(name)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("Set {name} in this PowerShell session, then run claimwatch smoke."))
}

fn client_builder() -> ClientBuilder {
    Client::builder()
        .redirect(redirect::Policy::none())
        .retry(retry::never())
}

fn build_request(client: &Client, model_id: &str, key: HeaderValue) -> Result<Request, String> {
    client
        .post(format!("{GEMINI_API}/{model_id}:generateContent"))
        .header("x-goog-api-key", key)
        .timeout(REQUEST_TIMEOUT)
        .json(&json!({
            "contents": [{ "parts": [{ "text": "Reply with one short greeting." }] }],
            "generationConfig": { "maxOutputTokens": 128 }
        }))
        .build()
        .map_err(|_| "Could not build the Gemini request. Check GEMINI_MODEL.".into())
}

fn send_request(client: &Client, request: Request) -> Result<Reply, String> {
    let response = client.execute(request).map_err(request_error)?;
    let status = response.status();
    let body = if status.is_success() {
        response.bytes().map_err(request_error)?.to_vec()
    } else {
        Vec::new()
    };
    Ok((status, body))
}

fn request_error(error: reqwest::Error) -> String {
    if error.is_timeout() {
        "Gemini request timed out."
    } else if error.is_connect() {
        "Could not connect to Gemini. Check your network connection."
    } else {
        "Gemini request failed while sending or reading the response."
    }
    .into()
}

fn validate_reply(status: StatusCode, body: &[u8]) -> Result<(), String> {
    if !status.is_success() {
        return Err(format!("Gemini returned HTTP {}.", status.as_u16()));
    }
    let response: Value =
        serde_json::from_slice(body).map_err(|_| "Gemini returned malformed JSON.")?;
    let has_answer = response["candidates"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|candidate| candidate["content"]["parts"].as_array())
        .flatten()
        .any(|part| {
            part["thought"].as_bool() != Some(true)
                && part["text"]
                    .as_str()
                    .is_some_and(|text| !text.trim().is_empty())
        });
    if !has_answer {
        return Err("Gemini returned no answer text.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::thread;

    const TEST_KEY: &str = "fake-key-for-unit-tests";
    const TEST_MODEL: &str = "gemini-test";
    const GREETING: &[u8] = br#"{"candidates":[{"content":{"parts":[{"text":"Hello!"}]}}]}"#;

    fn test_env(name: &str) -> Option<String> {
        match name {
            "GEMINI_API_KEY" => Some(TEST_KEY.into()),
            "GEMINI_MODEL" => Some(TEST_MODEL.into()),
            _ => None,
        }
    }

    #[test]
    fn help_succeeds_without_reading_configuration_or_sending() {
        let output = run(
            ["--help"].into_iter().map(str::to_owned),
            |_| panic!("help must not read Gemini configuration"),
            |_, _| panic!("help must not send a request"),
        )
        .unwrap();
        assert!(output.contains("Usage: claimwatch"));
        assert!(output.contains("smoke"));
    }

    #[test]
    fn missing_or_blank_configuration_fails_before_sending() {
        for name in ["GEMINI_API_KEY", "GEMINI_MODEL"] {
            for value in [None, Some(" \t")] {
                let error = run(
                    ["smoke"].into_iter().map(str::to_owned),
                    |variable| {
                        if variable == name {
                            value.map(str::to_owned)
                        } else {
                            test_env(variable)
                        }
                    },
                    |_, _| panic!("invalid configuration must not send a request"),
                )
                .unwrap_err();
                assert!(error.contains(&format!("Set {name}")));
                assert!(!error.contains(TEST_KEY));
            }
        }
    }

    #[test]
    fn smoke_sends_one_configured_request_and_reports_success() {
        let mut calls = 0;
        let output = run(["smoke"].into_iter().map(str::to_owned), test_env, |_, request| {
            calls += 1;
            assert_eq!(request.method(), reqwest::Method::POST);
            assert_eq!(
                request.url().as_str(),
                "https://generativelanguage.googleapis.com/v1beta/models/gemini-test:generateContent"
            );
            assert_eq!(request.headers()["x-goog-api-key"], TEST_KEY);
            assert!(request.headers()["x-goog-api-key"].is_sensitive());
            assert_eq!(request.timeout(), Some(&Duration::from_secs(10)));
            let body: Value = serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
            assert_eq!(body, json!({
                "contents": [{ "parts": [{ "text": "Reply with one short greeting." }] }],
                "generationConfig": { "maxOutputTokens": 128 }
            }));
            Ok((StatusCode::OK, GREETING.to_vec()))
        }).unwrap();
        assert_eq!(calls, 1);
        assert!(
            output
                .strip_prefix("GEMINI_OK model=gemini-test elapsed_ms=")
                .unwrap()
                .parse::<u128>()
                .is_ok()
        );
    }

    #[test]
    fn rejects_http_errors_malformed_json_and_empty_answers_without_leaking_details() {
        let secret_body = format!("provider error details {TEST_KEY}");
        for (status, body, reason) in [
            (StatusCode::BAD_GATEWAY, secret_body.as_bytes(), "Gemini returned HTTP 502."),
            (StatusCode::OK, secret_body.as_bytes(), "Gemini returned malformed JSON."),
            (StatusCode::OK, br#"{"candidates":[{"content":{"parts":[{"text":"  "},{"thought":true,"text":"thinking"}]}}]}"#.as_slice(), "Gemini returned no answer text."),
            (StatusCode::OK, br#"{}"#.as_slice(), "Gemini returned no answer text."),
        ] {
            let error = run(["smoke"].into_iter().map(str::to_owned), test_env, |_, _| Ok((status, body.to_vec()))).unwrap_err();
            assert_eq!(error, reason);
            assert!(!error.contains(TEST_KEY));
            assert!(!error.contains(&secret_body));
        }
    }

    #[test]
    fn real_transport_returns_redirect_without_following_it() {
        let response = b"HTTP/1.1 307 Temporary Redirect\r\nLocation: /redirected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let (result, requests) = loopback_exchange(Some(response));
        let (status, body) = result.unwrap();
        assert_eq!(status, StatusCode::TEMPORARY_REDIRECT);
        assert!(body.is_empty());
        assert_eq!(requests, 1);
    }

    #[test]
    fn real_transport_reports_timeout_without_leaking_details() {
        let (result, requests) = loopback_exchange(None);
        assert_eq!(result.unwrap_err(), "Gemini request timed out.");
        assert_eq!(requests, 1);
    }

    fn loopback_exchange(response: Option<&'static [u8]>) -> (Result<Reply, String>, usize) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut body_len = 0;
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                if let Some(length) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    body_len = length.trim().parse().unwrap();
                }
            }
            reader.read_exact(&mut vec![0; body_len]).unwrap();
            if let Some(response) = response {
                stream.write_all(response).unwrap();
            } else {
                thread::sleep(Duration::from_millis(600));
            }
            listener.set_nonblocking(true).unwrap();
            1 + usize::from(listener.accept().is_ok())
        });
        let client = client_builder().no_proxy().build().unwrap();
        let mut request =
            build_request(&client, TEST_MODEL, HeaderValue::from_static(TEST_KEY)).unwrap();
        *request.url_mut() = format!("http://{address}/v1beta/models/{TEST_MODEL}:generateContent")
            .parse()
            .unwrap();
        if response.is_none() {
            *request.timeout_mut() = Some(Duration::from_millis(250));
        }
        let result = send_request(&client, request);
        (result, server.join().unwrap())
    }
}
