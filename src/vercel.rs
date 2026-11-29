//! Thin Vercel Function adapters over [`crate::relay`].
//!
//! Each `api/*.rs` binary calls one of these handlers. Vercel rewrites keep the
//! client's root routes (`/health`, `/smoke`, `/compare`) working. The Gemini
//! client is blocking, so it runs on tokio's blocking pool and never stalls the
//! async executor.

use crate::hosted::Failure;
use crate::relay::{self, Route};
use http_body_util::{BodyExt, Limited};
use vercel_runtime::{Error, Request, Response, ResponseBody};

const REQUEST_BODY_NOT_ALLOWED: &[u8] = br#"{"error":"request_body_not_allowed"}"#;
const METHOD_NOT_ALLOWED: &[u8] = br#"{"error":"method_not_allowed"}"#;

/// `GET /health` reports that the function is running. It never calls Gemini.
pub async fn health(req: Request) -> Result<Response<ResponseBody>, Error> {
    if req.method().as_str() != "GET" {
        return json(405, "GET", METHOD_NOT_ALLOWED.to_vec());
    }
    json(200, "", br#"{"status":"ok"}"#.to_vec())
}

/// `POST /smoke` sends the fixed greeting to Gemini.
pub async fn smoke(req: Request) -> Result<Response<ResponseBody>, Error> {
    relay_route(Route::Smoke, req).await
}

/// `POST /compare` sends the fixed K2-18 b evidence to Gemini.
pub async fn compare(req: Request) -> Result<Response<ResponseBody>, Error> {
    relay_route(Route::Compare, req).await
}

async fn relay_route(route: Route, req: Request) -> Result<Response<ResponseBody>, Error> {
    if req.method().as_str() != "POST" {
        return json(405, "POST", METHOD_NOT_ALLOWED.to_vec());
    }
    if !body_is_empty(req.into_body()).await {
        return json(400, "", REQUEST_BODY_NOT_ALLOWED.to_vec());
    }
    let reply = tokio::task::spawn_blocking(move || relay::execute_from_env(route))
        .await
        .unwrap_or_else(|_| relay::failure_reply(relay::request_id(), "", 0, Failure::Upstream));
    json(reply.status, "", reply.body)
}

/// Reads at most one decoded byte. Any byte, or a body that cannot be read,
/// means the request is not the empty POST the client sends.
async fn body_is_empty<B>(body: B) -> bool
where
    B: BodyExt,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    match Limited::new(body, 1).collect().await {
        Ok(collected) => collected.to_bytes().is_empty(),
        Err(_) => false,
    }
}

fn json(status: u16, allow: &str, body: Vec<u8>) -> Result<Response<ResponseBody>, Error> {
    let mut response = Response::builder()
        .status(status)
        .header("Content-Type", "application/json")
        .header("Cache-Control", "no-store");
    if !allow.is_empty() {
        response = response.header("Allow", allow);
    }
    Ok(response.body(ResponseBody::from(body))?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;
    use http_body_util::{Empty, Full};

    #[tokio::test]
    async fn only_an_empty_body_is_accepted() {
        assert!(body_is_empty(Empty::<Bytes>::new()).await);
        assert!(body_is_empty(Full::new(Bytes::new())).await);
        assert!(!body_is_empty(Full::new(Bytes::from_static(b"x"))).await);
        assert!(!body_is_empty(Full::new(Bytes::from_static(b"{\"prompt\":\"hi\"}"))).await);
    }

    #[test]
    fn json_replies_are_uncached_and_list_the_allowed_method() {
        let response = json(405, "POST", METHOD_NOT_ALLOWED.to_vec()).unwrap();
        assert_eq!(response.status(), 405);
        assert_eq!(response.headers()["content-type"], "application/json");
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert_eq!(response.headers()["allow"], "POST");
        let ok = json(200, "", br#"{"status":"ok"}"#.to_vec()).unwrap();
        assert!(ok.headers().get("allow").is_none());
    }
}
