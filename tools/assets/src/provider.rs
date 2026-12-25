//! What an image service must do for this tool.

use std::fmt;
use std::time::Duration;

/// An amount of US dollars, in millionths so that sums and limits are exact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Usd(u64);

impl Usd {
    pub const fn from_cents(cents: u64) -> Self {
        Self(cents * 10_000)
    }

    pub fn from_dollars(dollars: f64) -> Option<Self> {
        (0.0..1e6)
            .contains(&dollars)
            .then(|| Self((dollars * 1e6).round() as u64))
    }

    pub fn dollars(self) -> f64 {
        self.0 as f64 / 1e6
    }

    pub fn times(self, count: usize) -> Self {
        Self(self.0 * count as u64)
    }
}

impl std::ops::Add for Usd {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self(self.0 + other.0)
    }
}

impl std::ops::Sub for Usd {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        Self(self.0.saturating_sub(other.0))
    }
}

impl std::str::FromStr for Usd {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        text.parse()
            .ok()
            .and_then(Self::from_dollars)
            .ok_or_else(|| "expected an amount in dollars, such as 0.50".into())
    }
}

impl fmt::Display for Usd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "${:.3}", self.dollars())
    }
}

pub struct ImageRequest<'a> {
    pub prompt: &'a str,
    pub transparent: bool,
}

#[derive(Debug)]
pub struct GeneratedImage {
    pub png: Vec<u8>,
    /// Missing if the service did not say.
    pub cost: Option<Usd>,
}

#[derive(Debug)]
pub enum SubmitError {
    /// The service turned the request down without charging.
    Refused(String),
    /// The request may have been accepted and charged.
    Uncertain(String),
}

#[derive(Debug)]
pub enum CollectError {
    /// The job failed and was refunded.
    Failed(String),
    /// Asking again will not help, such as when the service no longer knows the job.
    Lost(String),
    /// Asking again later may work.
    NotYet(String),
}

pub trait Provider {
    /// The exact text to submit for one image.
    fn request(&self, image: &ImageRequest) -> String;

    /// Asks what one image would cost, without paying.
    fn quote(&self, image: &ImageRequest) -> Result<Usd, String>;

    /// Orders and pays for an image, and returns the job making it. Sends `request` once.
    /// Submitting the same text and `request_id` again within `resend_within` returns the same
    /// job without a second charge.
    fn submit(&self, request: &str, request_id: &str) -> Result<String, SubmitError>;

    fn resend_within(&self) -> Duration;

    /// Waits for the image of a job. Free, however often it is asked. Gives every complete reply
    /// to `on_reply` before using it, except those that only say the job is still running.
    fn collect(
        &self,
        job: &str,
        on_reply: &mut dyn FnMut(&str),
    ) -> Result<GeneratedImage, CollectError>;
}
