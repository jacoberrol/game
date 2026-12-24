//! What an image service must do for this tool.

use std::fmt;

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
    pub cost: Usd,
}

pub trait Provider {
    /// Asks what one image would cost, without paying.
    fn quote(&self, request: &ImageRequest) -> Result<Usd, String>;

    /// Makes one image and pays for it. Must send the paid request at most once. `request_id`
    /// is unique to this image. Calls `on_job` as soon as the service names the job, so that a
    /// paid image can still be found if something fails later.
    fn generate(
        &self,
        request: &ImageRequest,
        request_id: &str,
        on_job: &mut dyn FnMut(&str),
    ) -> Result<GeneratedImage, String>;
}
