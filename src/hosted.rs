use crate::gemini::GeminiError;
use reqwest::{Url, blocking::Client, redirect, retry};
use serde::{Deserialize, Serialize};
use std::{env, io::Read, time::Duration};

const MAX_REPLY_BYTES: u64 = 16 * 1024;
const CLIENT_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    Timeout,
    Connection,
    Configuration,
    Quota,
    Unavailable,
    Upstream,
    Busy,
    Limit,
}

impl Failure {
    pub fn status(self) -> u16 {
        match self {
            Self::Timeout => 504,
            Self::Busy | Self::Unavailable => 503,
            Self::Quota | Self::Limit => 429,
            Self::Connection | Self::Configuration | Self::Upstream => 502,
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::Timeout => "Hosted Gemini request timed out.",
            Self::Connection => "The server could not connect to Gemini.",
            Self::Configuration => {
                "The server's Gemini key or model configuration needs attention."
            }
            Self::Quota => "Gemini reported a quota or rate limit.",
            Self::Unavailable => "Gemini is temporarily unavailable for the configured model.",
            Self::Upstream => "Gemini returned an unexpected response.",
            Self::Busy => "The demo is processing another request. Retry shortly.",
            Self::Limit => "The demo request limit has been reached.",
        }
    }
}

impl From<&GeminiError> for Failure {
    fn from(error: &GeminiError) -> Self {
        match error {
            GeminiError::Timeout => Self::Timeout,
            GeminiError::Connection => Self::Connection,
            GeminiError::Missing(_)
            | GeminiError::Setup(_)
            | GeminiError::Http(401 | 403 | 404) => Self::Configuration,
            GeminiError::Http(429) => Self::Quota,
            GeminiError::Http(503) => Self::Unavailable,
            _ => Self::Upstream,
        }
    }
}

#[derive(Deserialize, Serialize)]
pub struct WireReply {
    pub request_id: String,
    pub model: String,
    pub elapsed_ms: u64,
    pub text: Option<String>,
    pub error: Option<Failure>,
}

pub fn configured_url() -> Option<String> {
    env::var("CLAIMWATCH_API_URL")
        .ok()
        .filter(|url| !url.trim().is_empty())
}

pub fn request(base: &str, route: &str) -> Result<WireReply, GeminiError> {
    let url = endpoint(base, route)?;
    let error = |reason| GeminiError::Hosted {
        reason,
        request_id: None,
    };
    let client = Client::builder()
        .timeout(CLIENT_TIMEOUT)
        .redirect(redirect::Policy::none())
        .retry(retry::never())
        .build()
        .map_err(|_| error("Could not initialize the hosted ClaimWatch client."))?;
    let response = client.post(url).send().map_err(|err| {
        if err.is_timeout() {
            error("The hosted ClaimWatch server did not respond in time.")
        } else {
            error("Could not reach the hosted ClaimWatch server. Check the URL and connection.")
        }
    })?;
    let success = response.status().is_success();
    let mut body = Vec::new();
    response
        .take(MAX_REPLY_BYTES + 1)
        .read_to_end(&mut body)
        .map_err(|_| error("Could not read the hosted ClaimWatch response."))?;
    if body.len() as u64 > MAX_REPLY_BYTES {
        return Err(error(
            "The hosted ClaimWatch response exceeded its size limit.",
        ));
    }
    let reply = serde_json::from_slice(&body)
        .map_err(|_| error("The hosted ClaimWatch server returned an unexpected response."))?;
    accept_reply(reply, success)
}

fn endpoint(base: &str, route: &str) -> Result<Url, GeminiError> {
    const INVALID: GeminiError =
        GeminiError::Setup("Set CLAIMWATCH_API_URL to the HTTPS base URL for ClaimWatch.");
    let mut url = Url::parse(base.trim()).map_err(|_| INVALID)?;
    let loopback = matches!(url.host_str(), Some("127.0.0.1" | "[::1]"));
    if !matches!(route, "compare" | "smoke")
        || url.host_str().is_none()
        || !(url.scheme() == "https" || (url.scheme() == "http" && loopback))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.fragment().is_some()
        || url.query().is_some()
    {
        return Err(INVALID);
    }
    url.set_path(route);
    Ok(url)
}

fn accept_reply(reply: WireReply, success: bool) -> Result<WireReply, GeminiError> {
    if let Some(failure) = reply.error {
        let request_id = (reply.request_id.len() <= 40
            && reply
                .request_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'))
        .then_some(reply.request_id);
        return Err(GeminiError::Hosted {
            reason: failure.message(),
            request_id,
        });
    }
    if !success {
        return Err(GeminiError::Hosted {
            reason: "The hosted ClaimWatch server reported an error.",
            request_id: None,
        });
    }
    // Only server-generated identifiers and valid model IDs reach terminal output.
    if reply.request_id.is_empty()
        || reply.request_id.len() > 40
        || !reply
            .request_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        || reply.model.is_empty()
        || reply.model.len() > 120
        || !reply
            .model
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_./".contains(&byte))
    {
        return Err(GeminiError::Hosted {
            reason: "The hosted ClaimWatch metadata is invalid.",
            request_id: None,
        });
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosted_url_requires_https_except_for_loopback() {
        assert!(endpoint("https://claimwatch.example/", "compare").is_ok());
        assert!(endpoint("http://127.0.0.1:3000", "smoke").is_ok());
        assert!(endpoint("http://claimwatch.example", "smoke").is_err());
        assert!(endpoint("https://user:secret@claimwatch.example", "smoke").is_err());
    }

    #[test]
    fn upstream_error_stays_distinct_and_reports_request_id() {
        let reply = WireReply {
            request_id: "demo-1".into(),
            model: "test".into(),
            elapsed_ms: 20_000,
            text: None,
            error: Some(Failure::Timeout),
        };
        let error = accept_reply(reply, false).err().unwrap();
        assert!(error.to_string().contains("timed out"));
        assert!(error.to_string().contains("demo-1"));
    }

    #[test]
    fn hosted_client_uses_an_empty_post_without_credentials() {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let base = format!("http://{}", server.server_addr().to_ip().unwrap());
        let worker = std::thread::spawn(move || {
            let request = server
                .recv_timeout(Duration::from_secs(3))
                .unwrap()
                .expect("hosted client sent a request");
            assert_eq!(request.method(), &tiny_http::Method::Post);
            assert_eq!(request.url(), "/compare");
            assert_eq!(request.body_length().unwrap_or(0), 0);
            assert!(
                !request
                    .headers()
                    .iter()
                    .any(|header| header.field.equiv("x-goog-api-key")
                        || header.field.equiv("Authorization"))
            );
            request.respond(tiny_http::Response::from_string(
                r#"{"request_id":"demo-2","model":"test","elapsed_ms":23,"text":"verified later","error":null}"#,
            )).unwrap();
        });
        let reply = request(&base, "compare").unwrap();
        worker.join().unwrap();
        assert_eq!(reply.text.as_deref(), Some("verified later"));
        assert_eq!(reply.request_id, "demo-2");
    }
}
