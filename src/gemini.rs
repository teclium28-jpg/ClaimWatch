use reqwest::blocking::{Client, ClientBuilder, Request};
use reqwest::header::HeaderValue;
use reqwest::{StatusCode, redirect, retry};
use serde_json::{Value, json};
use std::env;
use std::error::Error;
use std::fmt::{self, Display, Formatter};
use std::time::{Duration, Instant};

const GEMINI_API: &str = "https://generativelanguage.googleapis.com/v1beta/models";
pub const GREETING: &str = "Reply with one short greeting.";
pub const SMOKE_GENERATION: Generation = Generation {
    timeout: Duration::from_secs(10),
    max_output_tokens: 128,
    json_response: false,
};

type Reply = (StatusCode, Vec<u8>);

pub struct Gemini {
    client: Client,
    model: String,
    key: HeaderValue,
}

#[derive(Clone, Copy)]
pub struct Generation {
    pub timeout: Duration,
    pub max_output_tokens: u32,
    pub json_response: bool,
}

pub struct Generated {
    pub text: Option<String>,
    pub elapsed: Duration,
    pub request_id: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum GeminiError {
    Missing(&'static str),
    Setup(&'static str),
    Timeout,
    Connection,
    Request,
    Http(u16),
    MalformedReply,
    Hosted {
        reason: &'static str,
        request_id: Option<String>,
    },
}

impl Display for GeminiError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(name) => write!(f, "Set {name} in this PowerShell session, then retry."),
            Self::Setup(message) => f.write_str(message),
            Self::Timeout => f.write_str("Gemini request timed out."),
            Self::Connection => {
                f.write_str("Could not connect to Gemini. Check your network connection.")
            }
            Self::Request => {
                f.write_str("Gemini request failed while sending or reading the response.")
            }
            Self::Http(status) => write!(f, "Gemini returned HTTP {status}."),
            Self::MalformedReply => f.write_str("Gemini returned malformed JSON."),
            Self::Hosted { reason, request_id } => {
                f.write_str(reason)?;
                if let Some(id) = request_id {
                    write!(f, " Request ID {id}.")?;
                }
                Ok(())
            }
        }
    }
}

impl Error for GeminiError {}

impl Gemini {
    pub fn from_env() -> Result<Self, GeminiError> {
        Self::from_lookup(|name| env::var(name).ok())
    }

    fn from_lookup(read_env: impl Fn(&str) -> Option<String>) -> Result<Self, GeminiError> {
        let required = |name| {
            read_env(name)
                .filter(|value| !value.trim().is_empty())
                .ok_or(GeminiError::Missing(name))
        };
        let key = required("GEMINI_API_KEY")?;
        let model = required("GEMINI_MODEL")?.trim().to_owned();
        let mut key = HeaderValue::from_str(key.trim()).map_err(|_| {
            GeminiError::Setup(
                "GEMINI_API_KEY contains invalid characters. Set it to your Gemini API key.",
            )
        })?;
        key.set_sensitive(true);
        let id = model_id(&model);
        if id.is_empty()
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        {
            return Err(GeminiError::Setup(
                "Set GEMINI_MODEL to a valid Gemini model ID.",
            ));
        }
        let client = client_builder()
            .build()
            .map_err(|_| GeminiError::Setup("Could not initialize the HTTPS client."))?;
        Ok(Self { client, model, key })
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn generate(&self, prompt: &str, generation: Generation) -> Result<Generated, GeminiError> {
        self.generate_with(prompt, generation, send_request)
    }

    fn generate_with(
        &self,
        prompt: &str,
        generation: Generation,
        send: impl FnOnce(&Client, Request) -> Result<Reply, GeminiError>,
    ) -> Result<Generated, GeminiError> {
        let request = self.build_request(prompt, generation)?;
        let start = Instant::now();
        let reply = send(&self.client, request)?;
        let text = extract_answer(reply)?;
        Ok(Generated {
            text,
            elapsed: start.elapsed(),
            request_id: None,
        })
    }

    fn build_request(&self, prompt: &str, generation: Generation) -> Result<Request, GeminiError> {
        let id = model_id(&self.model);
        let mut config = json!({"maxOutputTokens": generation.max_output_tokens});
        if generation.json_response {
            config["responseMimeType"] = json!("application/json");
        }
        self.client
            .post(format!("{GEMINI_API}/{id}:generateContent"))
            .header("x-goog-api-key", self.key.clone())
            .timeout(generation.timeout)
            .json(&json!({
                "contents": [{ "parts": [{ "text": prompt }] }],
                "generationConfig": config,
            }))
            .build()
            .map_err(|_| {
                GeminiError::Setup("Could not build the Gemini request. Check GEMINI_MODEL.")
            })
    }
}

fn model_id(model: &str) -> &str {
    model.strip_prefix("models/").unwrap_or(model)
}

fn client_builder() -> ClientBuilder {
    Client::builder()
        .redirect(redirect::Policy::none())
        .retry(retry::never())
}

fn send_request(client: &Client, request: Request) -> Result<Reply, GeminiError> {
    let response = client.execute(request).map_err(request_error)?;
    let status = response.status();
    let body = if status.is_success() {
        response.bytes().map_err(request_error)?.to_vec()
    } else {
        Vec::new()
    };
    Ok((status, body))
}

fn request_error(error: reqwest::Error) -> GeminiError {
    if error.is_timeout() {
        GeminiError::Timeout
    } else if error.is_connect() {
        GeminiError::Connection
    } else {
        GeminiError::Request
    }
}

fn extract_answer((status, body): Reply) -> Result<Option<String>, GeminiError> {
    if !status.is_success() {
        return Err(GeminiError::Http(status.as_u16()));
    }
    let response: Value = serde_json::from_slice(&body).map_err(|_| GeminiError::MalformedReply)?;
    let answer = response["candidates"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|candidate| candidate["content"]["parts"].as_array())
        .find_map(|parts| {
            let text: String = parts
                .iter()
                .filter(|part| part["thought"].as_bool() != Some(true))
                .filter_map(|part| part["text"].as_str())
                .collect();
            (!text.trim().is_empty()).then_some(text)
        });
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::thread;

    const TEST_KEY: &str = "fake-key-for-unit-tests";
    const TEST_MODEL: &str = "gemini-test";
    const TEST_GENERATION: Generation = Generation {
        timeout: Duration::from_secs(10),
        max_output_tokens: 128,
        json_response: false,
    };

    fn test_env(name: &str) -> Option<String> {
        match name {
            "GEMINI_API_KEY" => Some(TEST_KEY.into()),
            "GEMINI_MODEL" => Some(TEST_MODEL.into()),
            _ => None,
        }
    }

    #[test]
    fn missing_or_blank_configuration_fails_before_sending() {
        for name in ["GEMINI_API_KEY", "GEMINI_MODEL"] {
            for value in [None, Some(" \t")] {
                let result = Gemini::from_lookup(|variable| {
                    if variable == name {
                        value.map(str::to_owned)
                    } else {
                        test_env(variable)
                    }
                });
                assert!(matches!(result, Err(GeminiError::Missing(missing)) if missing == name));
            }
        }
    }

    #[test]
    fn sends_one_configured_request_and_extracts_generated_text() {
        let gemini = Gemini::from_lookup(test_env).unwrap();
        for json_response in [false, true] {
            let mut calls = 0;
            let answer = gemini.generate_with("Reply with one short greeting.", Generation { json_response, ..TEST_GENERATION }, |_, request| {
                calls += 1;
                assert_eq!(request.method(), reqwest::Method::POST);
                assert_eq!(request.url().as_str(), "https://generativelanguage.googleapis.com/v1beta/models/gemini-test:generateContent");
                assert_eq!(request.headers()["x-goog-api-key"], TEST_KEY);
                assert!(request.headers()["x-goog-api-key"].is_sensitive());
                assert_eq!(request.timeout(), Some(&Duration::from_secs(10)));
                let body: Value = serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
                let mut expected = json!({
                    "contents": [{ "parts": [{ "text": "Reply with one short greeting." }] }],
                    "generationConfig": { "maxOutputTokens": 128 },
                });
                if json_response {
                    expected["generationConfig"]["responseMimeType"] = json!("application/json");
                }
                assert_eq!(body, expected);
                let greeting = br#"{"candidates":[{"content":{"parts":[{"thought":true,"text":"thinking"},{"text":"Hel"},{"text":"lo!"}]}}]}"#;
                Ok((StatusCode::OK, greeting.to_vec()))
            }).unwrap();
            assert_eq!(calls, 1);
            assert_eq!(answer.text.as_deref(), Some("Hello!"));
        }
    }

    #[test]
    fn provider_errors_and_empty_answers_do_not_leak_details() {
        let secret = format!("provider error details {TEST_KEY}");
        for (status, expected) in [
            (StatusCode::BAD_GATEWAY, GeminiError::Http(502)),
            (StatusCode::OK, GeminiError::MalformedReply),
        ] {
            let error = extract_answer((status, secret.as_bytes().to_vec())).unwrap_err();
            assert_eq!(error, expected);
            assert!(!error.to_string().contains(TEST_KEY));
            assert!(!error.to_string().contains(&secret));
        }
        let thought_only = br#"{"candidates":[{"content":{"parts":[{"text":"  "},{"thought":true,"text":"thinking"}]}}]}"#;
        for body in [thought_only.as_slice(), b"{}".as_slice()] {
            assert_eq!(
                extract_answer((StatusCode::OK, body.to_vec())).unwrap(),
                None
            );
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
        assert_eq!(result.unwrap_err(), GeminiError::Timeout);
        assert_eq!(requests, 1);
    }

    fn loopback_exchange(response: Option<&'static [u8]>) -> (Result<Reply, GeminiError>, usize) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            listener.set_nonblocking(true).unwrap();
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("loopback accept failed: {error}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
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
        let mut gemini = Gemini::from_lookup(test_env).unwrap();
        gemini.client = client_builder().no_proxy().build().unwrap();
        let mut request = gemini
            .build_request("Reply with one short greeting.", TEST_GENERATION)
            .unwrap();
        *request.url_mut() = format!("http://{address}/v1beta/models/{TEST_MODEL}:generateContent")
            .parse()
            .unwrap();
        if response.is_none() {
            *request.timeout_mut() = Some(Duration::from_millis(250));
        }
        let result = send_request(&gemini.client, request);
        (result, server.join().unwrap())
    }
}
