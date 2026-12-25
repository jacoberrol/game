//! A file for every paid request, so that an image is never lost or paid for twice.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::provider::Usd;

/// Saved as `<texture>-<time>.json` before the request is sent, next to where the raw image
/// will be.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    /// Unique to this purchase. The provider charges only once for the same ID.
    pub request_id: String,
    /// Milliseconds since 1970.
    pub created: u64,
    /// Exactly what is sent. Sending the ID again is only safe with the same text.
    pub request: String,
    pub quoted_dollars: f64,
    /// What the provider calls the job, once it has said so.
    pub job: Option<String>,
    pub actual_dollars: Option<f64>,
    pub error: Option<String>,
    /// Nothing is left to collect: the image is saved, or the provider did not charge.
    pub settled: bool,
}

impl Record {
    pub fn new(texture: &str, request: String, quote: Usd) -> Result<Self, String> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| error.to_string())?;
        let created = now.as_millis() as u64;
        Ok(Self {
            request_id: format!("{texture}-{created}"),
            created,
            request,
            quoted_dollars: quote.dollars(),
            job: None,
            actual_dollars: None,
            error: None,
            settled: false,
        })
    }

    pub fn path(&self, folder: &Path) -> PathBuf {
        folder.join(format!("{}.json", self.request_id))
    }

    pub fn save(&self, folder: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|error| error.to_string())?;
        crate::write(&self.path(folder), text.as_bytes())
    }

    /// Whether it was made less than `limit` ago. False if the clock was set back since.
    pub fn is_newer_than(&self, limit: Duration) -> bool {
        SystemTime::now()
            .duration_since(UNIX_EPOCH + Duration::from_millis(self.created))
            .is_ok_and(|age| age < limit)
    }

    /// The purchase of this texture that is still open, if any. A file that cannot be read is
    /// an error, because it could be one.
    pub fn find_open(folder: &Path, texture: &str) -> Result<Option<Self>, String> {
        let entries = match fs::read_dir(folder) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            entries => entries.map_err(|error| format!("{}: {error}", folder.display()))?,
        };
        for entry in entries {
            let path = entry.map_err(|error| error.to_string())?.path();
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let is_record = name.ends_with(".json")
                && name
                    .split_once('-')
                    .is_some_and(|(name, _)| name == texture);
            if !is_record {
                continue;
            }
            let record: Self = fs::read_to_string(&path)
                .map_err(|error| error.to_string())
                .and_then(|text| serde_json::from_str(&text).map_err(|error| error.to_string()))
                .map_err(|error| {
                    format!(
                        "cannot tell if an earlier image was paid for: {error}. {}",
                        how_to_pay_again(&path)
                    )
                })?;
            if !record.settled {
                return Ok(Some(record));
            }
        }
        Ok(None)
    }
}

pub fn how_to_pay_again(path: &Path) -> String {
    format!(
        "It will not be paid for again unless you delete {}",
        path.display()
    )
}
