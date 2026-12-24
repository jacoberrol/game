//! The Retro Diffusion API: https://www.retrodiffusion.ai/app/guide/api

use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use serde::Deserialize;
use serde_json::{Value, json};
use ureq::http::{HeaderValue, Response};
use ureq::tls::TlsConfig;
use ureq::{Agent, Body};

use crate::picture::SIZE;
use crate::provider::{GeneratedImage, ImageRequest, Provider, Usd};

pub const NAME: &str = "retro-diffusion";
pub const KEY_VARIABLE: &str = "RETRO_DIFFUSION_API_KEY";
/// For showing the plan. The service is asked for the real price before each image.
pub const LISTED_PRICE: Usd = Usd::from_cents(3);

const ADDRESS: &str = "https://api.retrodiffusion.ai/v2";
/// Makes seamless block faces of 16 to 32 px.
const STYLE: &str = "rd_craft__texture";

pub struct RetroDiffusion {
    agent: Agent,
    address: String,
    key: HeaderValue,
    poll_every: Duration,
    give_up_after: Duration,
}

#[derive(Deserialize)]
struct Quote {
    balance_cost: f64,
}

#[derive(Deserialize)]
struct Accepted {
    task_id: String,
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
enum Task {
    Pending,
    Running,
    Succeeded { result: TaskResult },
    Failed { error: ServiceError },
}

#[derive(Deserialize)]
struct TaskResult {
    base64_images: Vec<String>,
    balance_cost: f64,
}

#[derive(Deserialize)]
struct ErrorReply {
    error: ServiceError,
}

#[derive(Deserialize)]
struct ServiceError {
    code: String,
    message: String,
}

impl RetroDiffusion {
    pub fn new(key: &str) -> Result<Self, String> {
        Self::with_address(ADDRESS, true, key)
    }

    fn with_address(address: &str, https_only: bool, key: &str) -> Result<Self, String> {
        // The message leaves out the cause, which could quote the key.
        let mut key =
            HeaderValue::from_str(key).map_err(|_| "the API key has invalid characters")?;
        key.set_sensitive(true);
        #[expect(
            deprecated,
            reason = "ring lacks post-quantum algorithms, but a second crypto library would \
                      make the choice ambiguous for the other crates"
        )]
        let crypto = Arc::new(rustls::crypto::ring::default_provider());
        let agent = Agent::config_builder()
            .https_only(https_only)
            // A redirect could carry the key to another address.
            .max_redirects(0)
            .proxy(None)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(60)))
            .tls_config(
                TlsConfig::builder()
                    .unversioned_rustls_crypto_provider(crypto)
                    .build(),
            )
            .build()
            .new_agent();
        Ok(Self {
            agent,
            address: address.into(),
            key,
            poll_every: Duration::from_secs(2),
            give_up_after: Duration::from_secs(300),
        })
    }

    fn body(request: &ImageRequest) -> Value {
        json!({
            "prompt": request.prompt,
            "prompt_style": STYLE,
            "width": SIZE,
            "height": SIZE,
            "num_images": 1,
            "remove_bg": request.transparent,
        })
    }

    fn post(&self) -> ureq::RequestBuilder<ureq::typestate::WithBody> {
        self.agent
            .post(format!("{}/inferences", self.address))
            .header("X-RD-Token", &self.key)
            .header("Content-Type", "application/json")
    }

    /// Asking again is free, so problems that may pass are not final until time runs out.
    fn wait_for(&self, task_id: &str) -> Result<TaskResult, String> {
        let url = format!("{}/inferences/tasks/{task_id}", self.address);
        let deadline = Instant::now() + self.give_up_after;
        loop {
            let reply = self.agent.get(&url).header("X-RD-Token", &self.key).call();
            let problem = match reply {
                Ok(reply) if may_pass(reply.status().as_u16()) => {
                    format!("status {}", reply.status())
                }
                Ok(reply) => match read(reply)? {
                    Task::Pending | Task::Running => "it is still running".into(),
                    Task::Succeeded { result } => return Ok(result),
                    Task::Failed { error } => {
                        return Err(format!(
                            "generation failed: {}: {}",
                            error.code, error.message
                        ));
                    }
                },
                Err(error) => error.to_string(),
            };
            if Instant::now() >= deadline {
                return Err(format!("gave up waiting: {problem}"));
            }
            std::thread::sleep(self.poll_every);
        }
    }
}

impl Provider for RetroDiffusion {
    fn quote(&self, request: &ImageRequest) -> Result<Usd, String> {
        let mut body = Self::body(request);
        body["check_cost"] = true.into();
        let reply = self
            .post()
            .send(body.to_string())
            .map_err(|error| error.to_string())?;
        let quote: Quote = read(reply)?;
        cost(quote.balance_cost)
    }

    fn generate(
        &self,
        request: &ImageRequest,
        request_id: &str,
        on_job: &mut dyn FnMut(&str),
    ) -> Result<GeneratedImage, String> {
        let reply = self
            .post()
            .header("Idempotency-Key", request_id)
            .send(Self::body(request).to_string())
            .map_err(|error| error.to_string())?;
        let Accepted { task_id } = read(reply)?;
        on_job(&task_id);
        // It becomes part of an address, so it must not be able to change which one.
        if !task_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err("unexpected reply: strange task ID".into());
        }

        let result = self.wait_for(&task_id)?;
        let [image] = result.base64_images.as_slice() else {
            return Err(format!(
                "unexpected reply: {} images instead of 1",
                result.base64_images.len()
            ));
        };
        let png = BASE64_STANDARD
            .decode(image)
            .map_err(|error| format!("unexpected reply: {error}"))?;
        Ok(GeneratedImage {
            png,
            cost: cost(result.balance_cost)?,
        })
    }
}

fn may_pass(status: u16) -> bool {
    status == 429 || status >= 500
}

fn cost(dollars: f64) -> Result<Usd, String> {
    Usd::from_dollars(dollars).ok_or_else(|| format!("unexpected reply: cost {dollars}"))
}

fn read<T: serde::de::DeserializeOwned>(mut reply: Response<Body>) -> Result<T, String> {
    let status = reply.status();
    let body = reply.body_mut().read_to_string();
    if !status.is_success() {
        let error = body.ok().and_then(|body| serde_json::from_str(&body).ok());
        return Err(match error {
            Some(ErrorReply { error }) => format!("{status}: {}: {}", error.code, error.message),
            None => status.to_string(),
        });
    }
    let body = body.map_err(|error| error.to_string())?;
    serde_json::from_str(&body).map_err(|error| format!("unexpected reply: {error}"))
}

#[cfg(test)]
pub mod stand_in {
    //! A local server that plays the service with a fixed list of replies.

    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super::RetroDiffusion;

    pub const KEY: &str = "rdpk-test-key";

    /// Everything the server was sent, headers and body, one entry per request.
    pub type Requests = Arc<Mutex<Vec<String>>>;

    /// Answers each connection with the next `(status, body)`, then stops listening.
    pub fn start(replies: Vec<(u16, String)>) -> (RetroDiffusion, Requests) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let requests = Requests::default();
        let seen = requests.clone();
        std::thread::spawn(move || {
            for (status, body) in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request = String::new();
                while !request.ends_with("\r\n\r\n") {
                    assert_ne!(reader.read_line(&mut request).unwrap(), 0);
                }
                let length = request
                    .lines()
                    .filter_map(|line| line.split_once(": "))
                    .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                    .map_or(0, |(_, value)| value.parse().unwrap());
                reader.take(length).read_to_string(&mut request).unwrap();
                seen.lock().unwrap().push(request);
                write!(
                    stream,
                    "HTTP/1.1 {status} Reply\r\nLocation: /elsewhere\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let mut provider = RetroDiffusion::with_address(&address, false, KEY).unwrap();
        provider.poll_every = Duration::from_millis(1);
        provider.give_up_after = Duration::from_millis(200);
        (provider, requests)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REQUEST: ImageRequest = ImageRequest {
        prompt: "moss",
        transparent: false,
    };

    fn accepted() -> (u16, String) {
        (202, r#"{"status": "accepted", "task_id": "t-1"}"#.into())
    }

    fn succeeded(images: &str) -> (u16, String) {
        let body = format!(
            r#"{{"status": "succeeded", "result": {{"base64_images": {images}, "balance_cost": 0.03}}}}"#
        );
        (200, body)
    }

    /// Runs `generate` against the replies. Returns the result and the requests sent.
    fn generate(replies: Vec<(u16, String)>) -> (Result<GeneratedImage, String>, Vec<String>) {
        let (provider, requests) = stand_in::start(replies);
        let result = provider.generate(&REQUEST, "moss-1", &mut |_| {});
        let requests = requests.lock().unwrap().clone();
        (result, requests)
    }

    #[test]
    fn waits_for_the_image_through_passing_problems() {
        let (result, requests) = generate(vec![
            accepted(),
            (200, r#"{"status": "pending"}"#.into()),
            (503, String::new()),
            (200, r#"{"status": "running"}"#.into()),
            succeeded(r#"["aGk="]"#),
        ]);
        let image = result.unwrap();
        assert_eq!(image.png, b"hi");
        assert_eq!(image.cost, Usd::from_cents(3));
        assert!(requests[0].starts_with("POST /inferences "));
        assert!(requests[0].contains("moss-1"));
        assert_eq!(requests.len(), 5);
        for poll in &requests[1..] {
            assert!(poll.starts_with("GET /inferences/tasks/t-1 "));
        }
    }

    #[test]
    fn every_request_carries_the_key() {
        let (provider, requests) = stand_in::start(vec![
            (200, r#"{"balance_cost": 0.03}"#.into()),
            accepted(),
            succeeded(r#"["aGk="]"#),
        ]);
        provider.quote(&REQUEST).unwrap();
        provider.generate(&REQUEST, "moss-1", &mut |_| {}).unwrap();
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        for request in requests.iter() {
            let key = request
                .lines()
                .filter_map(|line| line.split_once(": "))
                .find(|(name, _)| name.eq_ignore_ascii_case("x-rd-token"))
                .map(|(_, value)| value);
            assert_eq!(key, Some(stand_in::KEY), "{request}");
        }
    }

    #[test]
    fn a_quote_is_marked_as_free() {
        let (provider, requests) = stand_in::start(vec![(200, r#"{"balance_cost": 0.03}"#.into())]);
        assert_eq!(provider.quote(&REQUEST), Ok(Usd::from_cents(3)));
        let requests = requests.lock().unwrap();
        assert!(requests[0].contains(r#""check_cost":true"#));
        assert!(!requests[0].to_lowercase().contains("idempotency-key"));
    }

    #[test]
    fn a_paid_request_is_never_repeated() {
        for status in [302, 402, 429, 500, 503] {
            let (result, requests) =
                generate(vec![(status, String::new()), accepted(), accepted()]);
            assert!(result.unwrap_err().contains(&status.to_string()));
            assert_eq!(requests.len(), 1);
        }
    }

    #[test]
    fn a_failed_generation_gives_the_reason() {
        let failed = r#"{"status": "failed", "error": {"status_code": 502, "code": "inference_failed", "message": "Try again"}}"#;
        let (result, _) = generate(vec![accepted(), (200, failed.into())]);
        assert_eq!(
            result.unwrap_err(),
            "generation failed: inference_failed: Try again"
        );
    }

    #[test]
    fn malformed_replies_are_errors() {
        for replies in [
            vec![(202, "<html>".into())],
            vec![(202, r#"{"task_id": "../../elsewhere"}"#.into())],
            vec![accepted(), (200, r#"{"status": "succeeded"}"#.into())],
            vec![accepted(), succeeded("[]")],
            vec![accepted(), succeeded(r#"["%%%"]"#)],
        ] {
            let (result, _) = generate(replies);
            let error = result.unwrap_err();
            assert!(error.starts_with("unexpected reply"), "{error}");
        }
    }

    #[test]
    fn waiting_ends() {
        let (result, _) = generate(vec![accepted()]);
        assert!(result.unwrap_err().starts_with("gave up waiting"));
    }

    #[test]
    fn a_bad_key_is_not_quoted() {
        let error = RetroDiffusion::new("secret\n").err().unwrap();
        assert!(!error.contains("secret"));
    }

    #[test]
    fn the_real_service_is_only_reached_over_https() {
        assert!(ADDRESS.starts_with("https://"));
        let plain = RetroDiffusion::with_address("http://127.0.0.1:9", true, "key").unwrap();
        assert!(plain.quote(&REQUEST).unwrap_err().contains("https"));
    }
}
