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
use crate::provider::{CollectError, GeneratedImage, ImageRequest, Provider, SubmitError, Usd};

pub const NAME: &str = "retro-diffusion";
pub const KEY_VARIABLE: &str = "RETRO_DIFFUSION_API_KEY";
/// For showing the plan. The service is asked for the real price before each image.
pub const LISTED_PRICE: Usd = Usd::from_cents(3);

const ADDRESS: &str = "https://api.retrodiffusion.ai/v2";
/// Makes seamless block faces of 16 to 32 px.
const STYLE: &str = "rd_craft__texture";
/// The guide says to send a request again with the same key if the reply is lost, but not for
/// how long the key is remembered. So only do it soon after.
const RESEND_WITHIN: Duration = Duration::from_secs(60 * 60);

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
    #[serde(default)]
    base64_images: Vec<String>,
    balance_cost: Option<f64>,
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

    /// Asks about a job once. `Ok(None)` means it is still running.
    fn poll(
        &self,
        job: &str,
        on_reply: &mut dyn FnMut(&str),
    ) -> Result<Option<TaskResult>, CollectError> {
        let url = format!("{}/inferences/tasks/{job}", self.address);
        let reply = self
            .agent
            .get(&url)
            .header("X-RD-Token", &self.key)
            .call()
            .map_err(|error| CollectError::NotYet(error.to_string()))?;
        let status = reply.status().as_u16();
        // A reply that is cut off or garbled says nothing about the job.
        let text = read_text(reply).map_err(|error| match status {
            404 | 410 => {
                CollectError::Lost(format!("the provider does not know job {job}: {error}"))
            }
            _ => CollectError::NotYet(error),
        })?;
        let task = parse(&text);
        if !matches!(task, Ok(Task::Pending | Task::Running)) {
            on_reply(&text);
        }
        let task = task.map_err(CollectError::NotYet)?;
        match task {
            Task::Pending | Task::Running => Ok(None),
            Task::Succeeded { result } => Ok(Some(result)),
            Task::Failed { error } => Err(CollectError::Failed(format!(
                "generation failed: {}: {}",
                error.code, error.message
            ))),
        }
    }
}

impl Provider for RetroDiffusion {
    fn request(&self, image: &ImageRequest) -> String {
        Self::body(image).to_string()
    }

    fn quote(&self, image: &ImageRequest) -> Result<Usd, String> {
        let mut body = Self::body(image);
        body["check_cost"] = true.into();
        let reply = self
            .post()
            .send(body.to_string())
            .map_err(|error| error.to_string())?;
        let Quote { balance_cost } = read(reply)?;
        Usd::from_dollars(balance_cost)
            .ok_or_else(|| format!("unexpected reply: cost {balance_cost}"))
    }

    fn submit(&self, request: &str, request_id: &str) -> Result<String, SubmitError> {
        let reply = self
            .post()
            .header("Idempotency-Key", request_id)
            .send(request)
            .map_err(|error| SubmitError::Uncertain(error.to_string()))?;
        let status = reply.status().as_u16();
        let text = read_text(reply).map_err(|error| match status {
            // Bad input, key, balance or permission.
            400 | 401 | 402 | 403 | 413 | 422 => SubmitError::Refused(error),
            _ => SubmitError::Uncertain(error),
        })?;
        // An accepted job must stay findable, so an odd reply is quoted in full.
        let Accepted { task_id } =
            parse(&text).map_err(|error| SubmitError::Uncertain(format!("{error}: {text}")))?;
        // It becomes part of an address, so it must not be able to change which one.
        let valid = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
        if task_id.is_empty() || !task_id.bytes().all(valid) {
            return Err(SubmitError::Uncertain(format!(
                "unexpected reply: strange task ID: {text}"
            )));
        }
        Ok(task_id)
    }

    fn resend_within(&self) -> Duration {
        RESEND_WITHIN
    }

    fn collect(
        &self,
        job: &str,
        on_reply: &mut dyn FnMut(&str),
    ) -> Result<GeneratedImage, CollectError> {
        let deadline = Instant::now() + self.give_up_after;
        let result = loop {
            let problem = match self.poll(job, on_reply) {
                Ok(Some(result)) => break result,
                Ok(None) => "it is still running".into(),
                Err(CollectError::NotYet(problem)) => problem,
                Err(error) => return Err(error),
            };
            if Instant::now() >= deadline {
                return Err(CollectError::NotYet(format!("gave up waiting: {problem}")));
            }
            std::thread::sleep(self.poll_every);
        };
        let [image] = result.base64_images.as_slice() else {
            return Err(CollectError::Lost(format!(
                "job {job} came with {} images instead of 1",
                result.base64_images.len()
            )));
        };
        let png = BASE64_STANDARD.decode(image).map_err(|error| {
            CollectError::Lost(format!("job {job} came with a bad image: {error}"))
        })?;
        Ok(GeneratedImage {
            png,
            cost: result.balance_cost.and_then(Usd::from_dollars),
        })
    }
}

/// The body of a successful reply.
fn read_text(mut reply: Response<Body>) -> Result<String, String> {
    let status = reply.status();
    let body = reply.body_mut().read_to_string();
    if !status.is_success() {
        let error = body.ok().and_then(|body| serde_json::from_str(&body).ok());
        return Err(match error {
            Some(ErrorReply { error }) => format!("{status}: {}: {}", error.code, error.message),
            None => status.to_string(),
        });
    }
    body.map_err(|error| error.to_string())
}

fn parse<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, String> {
    serde_json::from_str(text).map_err(|error| format!("unexpected reply: {error}"))
}

fn read<T: serde::de::DeserializeOwned>(reply: Response<Body>) -> Result<T, String> {
    parse(&read_text(reply)?)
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

    /// Instead of a status: read the request, then hang up without a reply.
    pub const LOST: u16 = 0;
    /// Instead of a status: a 200 reply that ends 40 bytes early.
    pub const CUT_OFF: u16 = 1;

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
                let (status, missing) = match status {
                    LOST => continue,
                    CUT_OFF => (200, 40),
                    status => (status, 0),
                };
                write!(
                    stream,
                    "HTTP/1.1 {status} Reply\r\nLocation: /elsewhere\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len() + missing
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

    /// Orders and collects an image from the given replies. Returns the requests sent too.
    fn generate(replies: Vec<(u16, String)>) -> (Result<GeneratedImage, String>, Vec<String>) {
        let (provider, requests) = stand_in::start(replies);
        let result = provider
            .submit(&provider.request(&REQUEST), "moss-1")
            .map_err(|error| format!("{error:?}"))
            .and_then(|job| {
                provider
                    .collect(&job, &mut |_| {})
                    .map_err(|error| format!("{error:?}"))
            });
        let requests = requests.lock().unwrap().clone();
        (result, requests)
    }

    #[test]
    fn waits_for_the_image_through_passing_problems() {
        let (result, requests) = generate(vec![
            accepted(),
            (200, r#"{"status": "pending"}"#.into()),
            (503, String::new()),
            (stand_in::CUT_OFF, r#"{"status": "succeeded""#.into()),
            (stand_in::LOST, String::new()),
            (200, "<html>".into()),
            (200, r#"{"status": "running"}"#.into()),
            succeeded(r#"["aGk="]"#),
        ]);
        let image = result.unwrap();
        assert_eq!(image.png, b"hi");
        assert_eq!(image.cost, Some(Usd::from_cents(3)));
        assert!(requests[0].starts_with("POST /inferences "));
        assert!(requests[0].contains("moss-1"));
        assert_eq!(requests.len(), 8);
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
        let job = provider
            .submit(&provider.request(&REQUEST), "moss-1")
            .unwrap();
        provider.collect(&job, &mut |_| {}).unwrap();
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
    fn only_a_clear_refusal_counts_as_not_charged() {
        for (status, refused) in [
            (302, false),
            (402, true),
            (409, false),
            (429, false),
            (503, false),
        ] {
            let (provider, requests) =
                stand_in::start(vec![(status, String::new()), accepted(), accepted()]);
            let error = provider.submit("{}", "moss-1").unwrap_err();
            assert_eq!(
                matches!(error, SubmitError::Refused(_)),
                refused,
                "{error:?}"
            );
            // Never sent a second time.
            assert_eq!(requests.lock().unwrap().len(), 1);
        }
        for reply in [
            "<html>",
            r#"{"task_id": "../../elsewhere"}"#,
            r#"{"task_id": ""}"#,
        ] {
            let (provider, _) = stand_in::start(vec![(202, reply.into())]);
            let error = provider.submit("{}", "moss-1").unwrap_err();
            assert!(matches!(error, SubmitError::Uncertain(_)), "{error:?}");
        }
    }

    #[test]
    fn a_failed_generation_gives_the_reason() {
        let failed = r#"{"status": "failed", "error": {"status_code": 502, "code": "inference_failed", "message": "Try again"}}"#;
        let (provider, _) = stand_in::start(vec![(200, failed.into())]);
        let error = provider.collect("t-1", &mut |_| {}).unwrap_err();
        assert!(
            matches!(&error, CollectError::Failed(why) if why.contains("inference_failed: Try again")),
            "{error:?}"
        );
    }

    #[test]
    fn a_job_without_a_usable_image_is_lost() {
        for reply in [
            (404, String::new()),
            succeeded("[]"),
            succeeded(r#"["%%%"]"#),
        ] {
            let (provider, _) = stand_in::start(vec![reply]);
            let error = provider.collect("t-1", &mut |_| {}).unwrap_err();
            assert!(matches!(error, CollectError::Lost(_)), "{error:?}");
        }
    }

    #[test]
    fn an_image_without_a_price_is_still_delivered() {
        let reply = r#"{"status": "succeeded", "result": {"base64_images": ["aGk="]}}"#;
        let (provider, _) = stand_in::start(vec![(200, reply.into())]);
        let image = provider.collect("t-1", &mut |_| {}).unwrap();
        assert_eq!((image.png.as_slice(), image.cost), (&b"hi"[..], None));
    }

    #[test]
    fn waiting_ends() {
        let (result, _) = generate(vec![accepted()]);
        assert!(result.unwrap_err().starts_with("NotYet(\"gave up waiting"));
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
