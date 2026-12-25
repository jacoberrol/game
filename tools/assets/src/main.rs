//! Turns the prompts in `assets/manifest.toml` into finished textures.
//!
//! Without `--max-cost` it only shows what it would make and the estimated cost.

mod manifest;
mod picture;
mod provider;
mod record;
mod retro_diffusion;

use std::fs::{self, File, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;

use manifest::Texture;
use picture::Picture;
use provider::{CollectError, ImageRequest, Provider, SubmitError, Usd};
use record::{Record, how_to_pay_again};
use retro_diffusion::{KEY_VARIABLE, LISTED_PRICE, NAME, RetroDiffusion};

/// Makes the textures listed in assets/manifest.toml. Run it from the top of the repo.
#[derive(Parser)]
struct Args {
    /// Textures to make, even if they exist. Default: all that have no finished file yet, or
    /// with --reuse-raw, all that have a raw image.
    names: Vec<String>,
    /// Pay for images, up to this many dollars in total. Without it, nothing is made.
    #[arg(long, value_name = "DOLLARS")]
    max_cost: Option<Usd>,
    /// Finish the newest raw images again instead of paying for new ones.
    #[arg(long, conflicts_with = "max_cost")]
    reuse_raw: bool,
}

fn main() -> ExitCode {
    match run(&Args::parse(), Path::new("assets")) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &Args, assets: &Path) -> Result<(), String> {
    let studio = Studio::open(assets)?;
    if args.reuse_raw {
        return studio.reuse_raw(&args.names);
    }
    // Taken before choosing, so that textures another copy just finished are not chosen again.
    // Held until the end of the run.
    let _lock = args.max_cost.map(|_| studio.lock()).transpose()?;
    let chosen = studio.choose(&args.names, |texture| {
        !studio.finished_path(&texture.name).exists()
    })?;
    if chosen.is_empty() {
        println!("Every texture is finished. Name one to make it again.");
        return studio.write_sheet();
    }
    let (ordered, new): (Vec<&Texture>, Vec<_>) = chosen
        .iter()
        .partition(|texture| studio.is_ordered(texture));
    let names = |textures: &[&Texture]| {
        let names: Vec<_> = textures.iter().map(|t| t.name.as_str()).collect();
        names.join(", ")
    };
    if !ordered.is_empty() {
        println!("Ordered earlier, free to collect: {}", names(&ordered));
    }
    let estimate = LISTED_PRICE.times(new.len());
    println!(
        "{} images from {NAME}, about {estimate}: {}",
        new.len(),
        names(&new)
    );
    let Some(max_cost) = args.max_cost else {
        println!("Nothing was made. Add --max-cost <dollars> to make them.");
        return Ok(());
    };
    if estimate > max_cost {
        return Err(format!(
            "that is over the maximum of {max_cost}; nothing was made"
        ));
    }
    let key = std::env::var(KEY_VARIABLE).map_err(|_| {
        format!("{KEY_VARIABLE} is not set; run this through: tools/secret.sh run {NAME}")
    })?;
    studio.make(&chosen, &RetroDiffusion::new(&key)?, max_cost)
}

/// Why a texture was not made.
enum Problem {
    /// Only this one is affected.
    Skip(String),
    /// The next one would likely fail too, and may cost money.
    Stop(String),
}

impl Problem {
    /// The provider delivered something that cannot be used. If it was paid for in this run,
    /// the next one would be too.
    fn unusable(paid_now: bool, error: String) -> Self {
        if paid_now {
            Self::Stop(error)
        } else {
            Self::Skip(error)
        }
    }
}

/// A raw image that is saved, and its record, which is still open.
struct Obtained {
    raw: Vec<u8>,
    record: Record,
    paid_now: bool,
}

/// Why a raw image did not become a finished texture.
enum FinishError {
    /// It is not an image of the right kind.
    Unreadable(String),
    /// It breaks a rule for this texture.
    Rejected(String),
    /// This computer could not save the result.
    Write(String),
}

/// The assets folder and what its manifest and palette say.
struct Studio {
    finished: PathBuf,
    raw: PathBuf,
    textures: Vec<Texture>,
    palette: Vec<[u8; 3]>,
}

impl Studio {
    fn open(assets: &Path) -> Result<Self, String> {
        let read = |name: &str| {
            let path = assets.join(name);
            fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))
        };
        Ok(Self {
            finished: assets.join("textures"),
            raw: assets.join("raw"),
            textures: manifest::parse(&read("manifest.toml")?)
                .map_err(|error| format!("manifest.toml: {error}"))?,
            palette: picture::parse_palette(&read("palette.hex")?)
                .map_err(|error| format!("palette.hex: {error}"))?,
        })
    }

    fn finished_path(&self, name: &str) -> PathBuf {
        self.finished.join(format!("{name}.png"))
    }

    /// The named textures, or without names those that match `default`.
    fn choose(
        &self,
        names: &[String],
        default: impl Fn(&Texture) -> bool,
    ) -> Result<Vec<&Texture>, String> {
        if let Some(unknown) = names
            .iter()
            .find(|name| !self.textures.iter().any(|t| t.name == **name))
        {
            return Err(format!("{unknown} is not in the manifest"));
        }
        let wanted = |texture: &&Texture| {
            if names.is_empty() {
                default(texture)
            } else {
                names.contains(&texture.name)
            }
        };
        Ok(self.textures.iter().filter(wanted).collect())
    }

    /// Where raw images and the records of paying for them are.
    fn folder(&self) -> PathBuf {
        self.raw.join(NAME)
    }

    /// Makes sure that only one copy of the tool pays at a time. The lock ends with the
    /// returned file, even if the program crashes.
    fn lock(&self) -> Result<File, String> {
        let path = self.raw.join("lock");
        let failed = |error: std::io::Error| format!("{}: {error}", path.display());
        fs::create_dir_all(&self.raw).map_err(failed)?;
        let file = File::create(&path).map_err(failed)?;
        match file.try_lock() {
            Ok(()) => Ok(file),
            Err(TryLockError::WouldBlock) => {
                Err("another copy of this tool is making textures; nothing was made".into())
            }
            Err(TryLockError::Error(error)) => Err(failed(error)),
        }
    }

    /// Whether the provider already accepted an order that was not collected yet.
    fn is_ordered(&self, texture: &Texture) -> bool {
        Record::find_open(&self.folder(), &texture.name)
            .is_ok_and(|record| record.is_some_and(|record| record.job.is_some()))
    }

    /// Pays for and finishes each texture. Stops at the first one the provider fails to
    /// deliver; running again continues from there.
    fn make(
        &self,
        textures: &[&Texture],
        provider: &dyn Provider,
        max_cost: Usd,
    ) -> Result<(), String> {
        let mut spent = Usd::default();
        let result = self.each(textures, |texture| {
            let Obtained {
                raw,
                mut record,
                paid_now,
            } = self.obtain(texture, provider, max_cost, &mut spent)?;
            // The record stays open if the image can still be used or needs a person to look, so
            // that a later run starts from the saved image instead of paying again.
            let finished = match self.finish(texture, &raw) {
                Err(FinishError::Write(error)) => {
                    return Err(Problem::Stop(format!(
                        "{error}. The raw image is saved; run again to finish it for free"
                    )));
                }
                Err(FinishError::Unreadable(error)) => {
                    let path = record.path(&self.folder());
                    return Err(Problem::unusable(
                        paid_now,
                        format!(
                            "{error}. The raw image is {}. {}",
                            path.with_extension("png").display(),
                            how_to_pay_again(&path)
                        ),
                    ));
                }
                Err(FinishError::Rejected(error)) => Err(Problem::Skip(format!(
                    "{error}. The next run with --max-cost will pay for a new image, unless you \
                     change the manifest or palette and finish this one with --reuse-raw"
                ))),
                Ok(()) => Ok(()),
            };
            record.settled = true;
            record.save(&self.folder()).map_err(Problem::Stop)?;
            finished
        });
        println!("Spent {spent}.");
        result
    }

    /// Collects the image ordered earlier, or orders one. Saves the raw image and adds what this
    /// run paid to `spent`.
    fn obtain(
        &self,
        texture: &Texture,
        provider: &dyn Provider,
        max_cost: Usd,
        spent: &mut Usd,
    ) -> Result<Obtained, Problem> {
        let folder = self.folder();
        let within_budget = |spent: Usd, price: Usd| {
            if spent + price <= max_cost {
                return Ok(());
            }
            Err(Problem::Stop(format!(
                "it costs {price}, which would pass the maximum of {max_cost}"
            )))
        };

        let open = Record::find_open(&folder, &texture.name).map_err(Problem::Skip)?;
        let resending = open.is_some();
        let mut record = match open {
            Some(record) => record,
            None => {
                let image = ImageRequest {
                    prompt: &texture.prompt,
                    transparent: texture.transparent,
                };
                let quote = provider.quote(&image).map_err(Problem::Stop)?;
                within_budget(*spent, quote)?;
                let record = Record::new(&texture.name, provider.request(&image), quote)
                    .map_err(Problem::Stop)?;
                record.save(&folder).map_err(Problem::Stop)?;
                record
            }
        };
        let path = record.path(&folder);
        if resending && let Ok(raw) = fs::read(path.with_extension("png")) {
            // The last run ended just after saving the image.
            return Ok(Obtained {
                raw,
                record,
                paid_now: false,
            });
        }
        let unsettled = |error: &str| format!("{error}. {}", how_to_pay_again(&path));

        let mut paid_now = None;
        let job = match record.job.clone() {
            Some(job) => job,
            None => {
                let quote = Usd::from_dollars(record.quoted_dollars)
                    .ok_or_else(|| Problem::Skip(unsettled("its record has a bad price")))?;
                if resending {
                    if !record.is_newer_than(provider.resend_within()) {
                        return Err(Problem::Skip(unsettled(
                            "an earlier request got no answer, and is too old to send again safely",
                        )));
                    }
                    within_budget(*spent, quote)?;
                    println!("{}: sending the earlier request again", texture.name);
                }
                let job = match provider.submit(&record.request, &record.request_id) {
                    Ok(job) => job,
                    // After a resend, the first request may still have been charged.
                    Err(SubmitError::Refused(error)) if !resending => {
                        record.error = Some(error.clone());
                        record.settled = true;
                        record.save(&folder).map_err(Problem::Stop)?;
                        return Err(Problem::Stop(format!("{error}; it was not charged")));
                    }
                    Err(SubmitError::Refused(error) | SubmitError::Uncertain(error)) => {
                        *spent = *spent + quote;
                        record.error = Some(error.clone());
                        if let Err(error) = record.save(&folder) {
                            eprintln!("warning: could not save what went wrong: {error}");
                        }
                        return Err(Problem::Stop(unsettled(&format!(
                            "{error}; up to {quote} may have been charged. Run again within an \
                             hour of the first try to recover it"
                        ))));
                    }
                };
                *spent = *spent + quote;
                paid_now = Some(quote);
                record.job = Some(job.clone());
                // Already paid for, so keep going to receive the image.
                if let Err(error) = record.save(&folder) {
                    eprintln!("warning: could not save job {job}: {error}");
                }
                job
            }
        };

        let reply_path = path.with_extension("reply");
        let mut reply_saved = false;
        let collected = provider.collect(&job, &mut |reply| match write(
            &reply_path,
            reply.as_bytes(),
        ) {
            Ok(()) => reply_saved = true,
            Err(error) => eprintln!("warning: could not save the reply: {error}"),
        });
        let where_reply_is = if reply_saved {
            format!(
                ". The complete reply is in {}; the provider deletes results after 24 hours",
                reply_path.display()
            )
        } else {
            String::new()
        };
        let image = match collected {
            Ok(image) => image,
            Err(CollectError::Failed(error)) => {
                if let Some(quote) = paid_now {
                    *spent = *spent - quote;
                }
                record.error = Some(error.clone());
                record.settled = true;
                record.save(&folder).map_err(Problem::Stop)?;
                return Err(Problem::Stop(format!("{error}; it was refunded")));
            }
            Err(CollectError::Lost(error)) => {
                return Err(Problem::unusable(
                    paid_now.is_some(),
                    unsettled(&format!("{error}{where_reply_is}")),
                ));
            }
            Err(CollectError::NotYet(error)) => {
                return Err(Problem::Stop(unsettled(&format!(
                    "{error}{where_reply_is}. Run again within a day to collect it for free"
                ))));
            }
        };
        if let (Some(quote), Some(cost)) = (paid_now, image.cost) {
            *spent = *spent - quote + cost;
        }
        match image.cost {
            Some(cost) => println!("{}: made for {cost}", texture.name),
            None => println!("{}: made, but the price is unknown", texture.name),
        }
        write(&path.with_extension("png"), &image.png).map_err(Problem::Stop)?;
        record.actual_dollars = image.cost.map(Usd::dollars);
        record.save(&folder).map_err(Problem::Stop)?;
        Ok(Obtained {
            raw: image.png,
            record,
            paid_now: paid_now.is_some(),
        })
    }

    /// Finishes textures from raw images that were paid for earlier.
    fn reuse_raw(&self, names: &[String]) -> Result<(), String> {
        let chosen = self.choose(names, |texture| {
            let raw = self.newest_raw(&texture.name);
            if let Err(error) = &raw {
                println!("{}: skipped: {error}", texture.name);
            }
            raw.is_ok()
        })?;
        self.each(&chosen, |texture| {
            self.newest_raw(&texture.name)
                .and_then(|raw| {
                    self.finish(texture, &raw).map_err(|error| match error {
                        FinishError::Unreadable(error)
                        | FinishError::Rejected(error)
                        | FinishError::Write(error) => error,
                    })
                })
                .map_err(Problem::Skip)
        })
    }

    /// The last raw image made for a texture.
    fn newest_raw(&self, name: &str) -> Result<Vec<u8>, String> {
        let folder = self.folder();
        let newest = fs::read_dir(&folder)
            .map_err(|error| format!("{}: {error}", folder.display()))?
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                let (texture, time) = path.file_name()?.to_str()?.split_once('-')?;
                let time: u128 = time.strip_suffix(".png")?.parse().ok()?;
                (texture == name).then_some((time, path))
            })
            .max()
            .ok_or("it has no raw image")?;
        fs::read(&newest.1).map_err(|error| error.to_string())
    }

    /// Runs `make_one` for each texture, then draws the sheet and reports all problems.
    fn each(
        &self,
        textures: &[&Texture],
        mut make_one: impl FnMut(&Texture) -> Result<(), Problem>,
    ) -> Result<(), String> {
        let mut problems = Vec::new();
        for texture in textures {
            let name = &texture.name;
            match make_one(texture) {
                Ok(()) => println!("{name}: finished"),
                Err(Problem::Skip(error)) => problems.push(format!("{name}: not written: {error}")),
                Err(Problem::Stop(error)) => {
                    problems.push(format!("{name}: {error}; stopped here"));
                    break;
                }
            }
        }
        if let Err(error) = self.write_sheet() {
            problems.push(error);
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("\n       "))
        }
    }

    fn finish(&self, texture: &Texture, raw: &[u8]) -> Result<(), FinishError> {
        let mut picture = Picture::decode(raw).map_err(FinishError::Unreadable)?;
        picture
            .clear(&texture.clear)
            .map_err(FinishError::Rejected)?;
        let small = picture::shrink(&picture).map_err(FinishError::Unreadable)?;
        let matched = picture::match_palette(&small, &self.palette, texture.transparent)
            .map_err(FinishError::Rejected)?;
        if texture.transparent && !matched.has_see_through() {
            return Err(FinishError::Rejected(
                "it is marked `transparent` but has no see-through pixels; list the raw image's \
                 colors to remove as `clear` in the manifest, then finish it for free with \
                 --reuse-raw"
                    .into(),
            ));
        }
        if texture.tiles {
            picture::check_tiling(&matched).map_err(FinishError::Rejected)?;
        }
        matched
            .encode()
            .and_then(|png| write(&self.finished_path(&texture.name), &png))
            .map_err(FinishError::Write)
    }

    /// Draws all finished textures on one sheet, in manifest order.
    fn write_sheet(&self) -> Result<(), String> {
        let mut names = Vec::new();
        let mut pictures = Vec::new();
        for texture in &self.textures {
            let path = self.finished_path(&texture.name);
            if path.exists() {
                let bytes = fs::read(&path).map_err(|error| error.to_string())?;
                let picture = Picture::decode(&bytes)
                    .and_then(|picture| picture::shrink(&picture))
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                names.push(texture.name.as_str());
                pictures.push(picture);
            }
        }
        if pictures.is_empty() {
            return Ok(());
        }
        let path = self.raw.join("sheet.png");
        write(&path, &picture::sheet(&pictures)?)?;
        println!(
            "Sheet, left to right, two per row: {}: {}",
            path.display(),
            names.join(", ")
        );
        Ok(())
    }
}

/// Writes a file so that a crash leaves either the old content or the new, never a part.
fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let folder = path.parent().unwrap_or(Path::new("."));
    let partial = path.with_extension("partial");
    let write = || {
        fs::create_dir_all(folder)?;
        let mut file = File::create(&partial)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&partial, path)?;
        File::open(folder)?.sync_all()
    };
    write().map_err(|error| format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use base64::Engine;
    use base64::prelude::BASE64_STANDARD;
    use tempfile::TempDir;

    use super::*;
    use crate::retro_diffusion::stand_in::{self, KEY};

    const MANIFEST: &str = r#"
        [[texture]]
        name = "moss"
        prompt = "soft moss"

        [[texture]]
        name = "sand"
        prompt = "fine sand"
    "#;

    fn assets() -> TempDir {
        let folder = TempDir::new().unwrap();
        fs::write(folder.path().join("manifest.toml"), MANIFEST).unwrap();
        fs::write(
            folder.path().join("palette.hex"),
            "000000\n808080\nffffff\n",
        )
        .unwrap();
        folder
    }

    fn quote(dollars: f64) -> (u16, String) {
        (200, format!(r#"{{"balance_cost": {dollars}}}"#))
    }

    fn accepted() -> (u16, String) {
        (202, r#"{"status": "accepted", "task_id": "t-1"}"#.into())
    }

    fn image(picture: &Picture, dollars: f64) -> (u16, String) {
        let data = BASE64_STANDARD.encode(picture.encode().unwrap());
        let body = format!(
            r#"{{"status": "succeeded", "result": {{"base64_images": ["{data}"], "balance_cost": {dollars}}}}}"#
        );
        (200, body)
    }

    /// Nearly black and white squares, twice the finished size.
    fn checkers() -> Picture {
        Picture::from_fn(32, |x, y| {
            if (x / 8 + y / 8) % 2 == 0 {
                [20, 20, 20, 255]
            } else {
                [240, 240, 240, 255]
            }
        })
    }

    /// Dark on the left to bright on the right.
    fn gradient() -> Picture {
        Picture::from_fn(16, |x, _| {
            let value = x as u8 * 16;
            [value, value, value, 255]
        })
    }

    /// Makes every texture from the given replies. Returns all requests sent.
    fn make_all(
        assets: &TempDir,
        replies: Vec<(u16, String)>,
        max: u64,
    ) -> (Result<(), String>, Vec<String>) {
        let studio = Studio::open(assets.path()).unwrap();
        let (provider, requests) = stand_in::start(replies);
        let textures = studio.choose(&[], |_| true).unwrap();
        let result = studio.make(&textures, &provider, Usd::from_cents(max));
        let requests = requests.lock().unwrap().clone();
        (result, requests)
    }

    /// Like `make_all`, but only counts the paid requests.
    fn make(
        assets: &TempDir,
        replies: Vec<(u16, String)>,
        max: u64,
    ) -> (Result<(), String>, usize) {
        let (result, requests) = make_all(assets, replies, max);
        let paid = requests
            .iter()
            .filter(|r| r.starts_with("POST") && !r.contains("check_cost"))
            .count();
        (result, paid)
    }

    /// The saved details of every request, joined.
    fn details(assets: &TempDir) -> String {
        fs::read_dir(assets.path().join("raw").join(NAME))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|e| e == "json"))
            .map(|path| fs::read_to_string(path).unwrap())
            .collect()
    }

    #[test]
    fn a_reply_becomes_a_finished_texture() {
        let assets = assets();
        let one = || [quote(0.03), accepted(), image(&checkers(), 0.03)];
        let (result, paid) = make(&assets, [one(), one()].concat(), 6);
        result.unwrap();
        assert_eq!(paid, 2);

        for name in ["moss", "sand"] {
            let bytes = fs::read(assets.path().join(format!("textures/{name}.png"))).unwrap();
            let expected = Picture::from_fn(16, |x, y| {
                if (x / 4 + y / 4) % 2 == 0 {
                    [0, 0, 0, 255]
                } else {
                    [255; 4]
                }
            });
            assert_eq!(Picture::decode(&bytes).unwrap(), expected);
        }
        assert!(assets.path().join("raw/sheet.png").exists());
        let details = details(&assets);
        assert!(details.contains(r#""actual_dollars": 0.03"#));
        assert!(!details.contains(KEY));
    }

    #[test]
    fn a_failed_generation_ends_the_run() {
        let assets = assets();
        let failed =
            r#"{"status": "failed", "error": {"code": "provider_busy", "message": "Busy"}}"#;
        let (result, paid) = make(
            &assets,
            vec![quote(0.03), accepted(), (200, failed.into()), quote(0.03)],
            100,
        );
        let error = result.unwrap_err();
        assert!(error.contains("provider_busy"));
        assert!(!error.contains("sand"), "went on to the next: {error}");
        assert_eq!(paid, 1);
        assert!(!assets.path().join("textures").exists());
        assert!(details(&assets).contains("t-1"));
    }

    #[test]
    fn spending_stops_at_the_maximum() {
        // The first image costs more than quoted, which leaves too little for the second.
        let folder = assets();
        let replies = vec![
            quote(0.03),
            accepted(),
            image(&checkers(), 0.05),
            quote(0.03),
        ];
        let (result, paid) = make(&folder, replies, 7);
        assert!(result.unwrap_err().contains("maximum"));
        assert_eq!(paid, 1);

        // The price went up since it was listed.
        let (result, paid) = make(&assets(), vec![quote(0.5)], 7);
        assert!(result.unwrap_err().contains("maximum"));
        assert_eq!(paid, 0);
    }

    #[test]
    fn a_plan_over_the_maximum_makes_nothing() {
        let assets = assets();
        let args = Args::parse_from(["game-assets", "--max-cost", "0.05"]);
        assert!(run(&args, assets.path()).unwrap_err().contains("maximum"));
        let args = Args::parse_from(["game-assets"]);
        run(&args, assets.path()).unwrap();
        assert!(!folder(&assets).exists());
        assert!(Args::try_parse_from(["game-assets", "--max-cost", "-1"]).is_err());
        assert!(Args::try_parse_from(["game-assets", "--max-cost", "NaN"]).is_err());
    }

    #[test]
    fn a_texture_that_does_not_tile_is_not_written() {
        let assets = assets();
        let replies = vec![
            quote(0.03),
            accepted(),
            image(&gradient(), 0.03),
            quote(0.03),
            accepted(),
            image(&checkers(), 0.03),
        ];
        let (result, _) = make(&assets, replies, 100);
        let error = result.unwrap_err();
        assert!(error.contains("moss: not written: it does not tile"));
        assert!(error.contains("will pay for a new image"), "{error}");
        assert!(error.contains("--reuse-raw"), "{error}");
        assert!(open_record(&assets).is_none());
        assert!(!assets.path().join("textures/moss.png").exists());
        assert!(assets.path().join("textures/sand.png").exists());

        // The manifest can allow it, and the paid image is still there to use.
        let manifest = MANIFEST.replacen("prompt", "tiles = false\nprompt", 1);
        fs::write(assets.path().join("manifest.toml"), manifest).unwrap();
        let args = Args::parse_from(["game-assets", "--reuse-raw"]);
        run(&args, assets.path()).unwrap();
        assert!(assets.path().join("textures/moss.png").exists());
    }

    #[test]
    fn a_transparent_texture_without_see_through_pixels_is_not_written() {
        let assets = moss_only();
        let set = |rules: &str| {
            let manifest = fs::read_to_string(assets.path().join("manifest.toml")).unwrap();
            let manifest = manifest.replacen("prompt", &format!("{rules}\nprompt"), 1);
            fs::write(assets.path().join("manifest.toml"), manifest).unwrap();
        };
        set("transparent = true");
        let replies = vec![quote(0.03), accepted(), image(&checkers(), 0.03)];
        let error = make(&assets, replies, 100).0.unwrap_err();
        assert!(error.contains("no see-through pixels"), "{error}");
        assert!(error.contains("`clear`"), "{error}");
        assert!(error.contains("--reuse-raw"), "{error}");
        let moss = assets.path().join("textures/moss.png");
        assert!(!moss.exists());

        // Clearing a color fixes it without paying again.
        set("clear = [\"141414\"]");
        let args = Args::parse_from(["game-assets", "--reuse-raw"]);
        run(&args, assets.path()).unwrap();
        let finished = Picture::decode(&fs::read(moss).unwrap()).unwrap();
        assert_eq!(finished.at(0, 0), [0; 4]);
        assert_eq!(finished.at(4, 0), [255; 4]);
    }

    /// Saves a raw image as if it had been paid for at `time`.
    fn save_raw(assets: &TempDir, name: &str, time: u64, picture: &Picture) {
        let path = assets.path().join(format!("raw/{NAME}/{name}-{time}.png"));
        write(&path, &picture.encode().unwrap()).unwrap();
    }

    #[test]
    fn reusing_skips_textures_without_a_raw_image() {
        let assets = assets();
        // The texture without one comes first in the manifest.
        save_raw(&assets, "sand", 1, &checkers());
        let sand = assets.path().join("textures/sand.png");

        let named = Args::parse_from(["game-assets", "--reuse-raw", "moss", "sand"]);
        let error = run(&named, assets.path()).unwrap_err();
        assert!(
            error.contains("moss: not written: it has no raw image"),
            "{error}"
        );
        assert!(sand.exists());

        fs::remove_file(&sand).unwrap();
        run(
            &Args::parse_from(["game-assets", "--reuse-raw"]),
            assets.path(),
        )
        .unwrap();
        assert!(sand.exists());
    }

    #[test]
    fn reusing_redoes_finished_textures_from_the_newest_raw_image() {
        let assets = assets();
        let args = Args::parse_from(["game-assets", "--reuse-raw"]);
        let plain = |value| Picture::from_fn(16, |_, _| [value, value, value, 255]);
        let moss = || {
            let bytes = fs::read(assets.path().join("textures/moss.png")).unwrap();
            Picture::decode(&bytes).unwrap()
        };
        save_raw(&assets, "moss", 9, &plain(0));
        save_raw(&assets, "moss", 10, &plain(255));
        run(&args, assets.path()).unwrap();
        assert_eq!(moss(), plain(255));

        fs::write(assets.path().join("palette.hex"), "808080\n").unwrap();
        run(&args, assets.path()).unwrap();
        assert_eq!(moss(), plain(128));
    }

    #[test]
    fn only_transparent_textures_ask_for_no_background() {
        let assets = assets();
        let manifest = MANIFEST.replacen(
            "prompt",
            "transparent = true\nclear = [\"141414\"]\nprompt",
            1,
        );
        fs::write(assets.path().join("manifest.toml"), manifest).unwrap();
        let one = || [quote(0.03), accepted(), image(&checkers(), 0.03)];
        let studio = Studio::open(assets.path()).unwrap();
        let (provider, requests) = stand_in::start([one(), one()].concat());
        let textures = studio.choose(&[], |_| true).unwrap();
        studio
            .make(&textures, &provider, Usd::from_cents(6))
            .unwrap();

        let requests = requests.lock().unwrap();
        let posts: Vec<_> = requests.iter().filter(|r| r.starts_with("POST")).collect();
        // A quote and a paid request for each.
        assert_eq!(posts.len(), 4);
        for post in posts {
            let expected = post.contains("soft moss");
            assert!(
                post.contains(&format!(r#""remove_bg":{expected}"#)),
                "{post}"
            );
        }
    }

    /// Assets with a single texture.
    fn moss_only() -> TempDir {
        let assets = assets();
        let end = MANIFEST.rfind("[[texture]]").unwrap();
        fs::write(assets.path().join("manifest.toml"), &MANIFEST[..end]).unwrap();
        assets
    }

    fn folder(assets: &TempDir) -> PathBuf {
        assets.path().join("raw").join(NAME)
    }

    fn open_record(assets: &TempDir) -> Option<Record> {
        Record::find_open(&folder(assets), "moss").unwrap()
    }

    fn lost() -> (u16, String) {
        (stand_in::LOST, String::new())
    }

    #[test]
    fn a_later_run_collects_a_job_without_paying() {
        let assets = moss_only();
        // The job is accepted, then nothing answers until time runs out.
        let (result, count) = make(&assets, vec![quote(0.03), accepted()], 3);
        assert!(result.unwrap_err().contains("gave up waiting"));
        assert_eq!(count, 1);

        let (result, requests) = make_all(&assets, vec![image(&checkers(), 0.03)], 0);
        result.unwrap();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].starts_with("GET /inferences/tasks/t-1 "));
        assert!(assets.path().join("textures/moss.png").exists());
        assert!(open_record(&assets).is_none());
    }

    #[test]
    fn a_saved_image_is_used_after_a_crash() {
        let assets = moss_only();
        make(&assets, vec![quote(0.03), accepted()], 3)
            .0
            .unwrap_err();
        let id = open_record(&assets).unwrap().request_id;
        let raw = checkers().encode().unwrap();
        fs::write(folder(&assets).join(format!("{id}.png")), raw).unwrap();
        let (result, requests) = make_all(&assets, vec![], 0);
        result.unwrap();
        assert!(requests.is_empty());
        assert!(open_record(&assets).is_none());
    }

    #[test]
    fn a_request_without_a_reply_is_sent_again_unchanged() {
        let assets = moss_only();
        let (result, first) = make_all(&assets, vec![quote(0.03), lost()], 3);
        assert!(result.is_err());

        // It may be charged now, so it must fit the maximum.
        let (result, requests) = make_all(&assets, vec![accepted()], 2);
        assert!(result.unwrap_err().contains("maximum"));
        assert!(requests.is_empty());

        // A changed prompt must not change what is sent.
        let path = assets.path().join("manifest.toml");
        let manifest = fs::read_to_string(&path).unwrap();
        fs::write(&path, manifest.replace("soft moss", "other moss")).unwrap();
        let (result, second) = make_all(&assets, vec![accepted(), image(&checkers(), 0.03)], 3);
        result.unwrap();
        assert_eq!(second.len(), 2);
        // The host has the port of each stand-in server.
        let without_host = |request: &String| -> Vec<String> {
            let lines = request.lines().map(str::to_lowercase);
            lines.filter(|line| !line.starts_with("host:")).collect()
        };
        assert!(first[1].contains(r#""prompt":"soft moss""#));
        assert!(first[1].to_lowercase().contains("idempotency-key: moss-"));
        assert_eq!(without_host(&first[1]), without_host(&second[0]));
    }

    #[test]
    fn a_resent_request_counts_as_spent() {
        let assets = assets();
        make(&assets, vec![quote(0.03), lost()], 6).0.unwrap_err();
        // Without a price in the reply, the quote counts.
        let (status, body) = image(&checkers(), 0.03);
        let unpriced = (status, body.replace("balance_cost", "other"));
        let replies = vec![accepted(), unpriced, quote(0.03), accepted()];
        let (result, count) = make(&assets, replies, 5);
        assert!(result.unwrap_err().contains("sand: it costs"));
        assert_eq!(count, 1);
    }

    #[test]
    fn a_request_that_is_too_old_is_not_sent_again() {
        let assets = moss_only();
        make(&assets, vec![quote(0.03), lost()], 3).0.unwrap_err();
        let mut record = open_record(&assets).unwrap();
        record.created -= 61 * 60 * 1000;
        // The name stays the same: it holds the ID, which has the old time.
        record.save(&folder(&assets)).unwrap();

        let (result, requests) = make_all(&assets, vec![accepted()], 100);
        let error = result.unwrap_err();
        let path = record.path(&folder(&assets));
        assert!(error.contains("too old"), "{error}");
        assert!(error.contains(&format!("delete {}", path.display())));
        assert!(requests.is_empty());

        // Deleting the file allows a new payment.
        fs::remove_file(path).unwrap();
        let replies = vec![quote(0.03), accepted(), image(&checkers(), 0.03)];
        make(&assets, replies, 3).0.unwrap();
    }

    #[test]
    fn a_job_the_provider_does_not_know_is_not_paid_for_again() {
        let assets = moss_only();
        make(&assets, vec![quote(0.03), accepted()], 3)
            .0
            .unwrap_err();
        for _ in 0..2 {
            let replies = vec![(404, String::new()), quote(0.03), accepted()];
            let (result, requests) = make_all(&assets, replies, 100);
            let error = result.unwrap_err();
            assert!(error.contains("does not know job t-1"), "{error}");
            assert!(error.contains("unless you delete"), "{error}");
            assert_eq!(requests.len(), 1);
        }
    }

    #[test]
    fn a_refusal_only_settles_a_request_sent_once() {
        let refused = || (402, String::new());
        let assets = moss_only();
        make(&assets, vec![quote(0.03), refused()], 3)
            .0
            .unwrap_err();
        assert!(open_record(&assets).is_none());

        // The lost request may have been charged, and used up the balance.
        make(&assets, vec![quote(0.03), lost()], 3).0.unwrap_err();
        make(&assets, vec![refused()], 3).0.unwrap_err();
        assert!(open_record(&assets).is_some());
    }

    #[test]
    fn a_refunded_job_may_be_bought_again() {
        let assets = moss_only();
        let failed = r#"{"status": "failed", "error": {"code": "x", "message": "y"}}"#;
        let replies = vec![quote(0.03), accepted(), (200, failed.into())];
        make(&assets, replies, 3).0.unwrap_err();
        let replies = vec![quote(0.03), accepted(), image(&checkers(), 0.03)];
        let (result, count) = make(&assets, replies, 3);
        result.unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn nothing_is_paid_if_the_record_cannot_be_saved() {
        let assets = moss_only();
        fs::create_dir_all(folder(&assets)).unwrap();
        let mut permissions = fs::metadata(folder(&assets)).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(folder(&assets), permissions).unwrap();
        let (result, requests) = make_all(&assets, vec![quote(0.03), accepted()], 3);
        assert!(result.is_err());
        // Only the free quote.
        assert_eq!(requests.len(), 1);
    }

    #[test]
    fn a_damaged_record_is_not_ignored() {
        let assets = moss_only();
        fs::create_dir_all(folder(&assets)).unwrap();
        fs::write(folder(&assets).join("moss-1.json"), "{").unwrap();
        let (result, requests) = make_all(&assets, vec![quote(0.03), accepted()], 3);
        assert!(result.unwrap_err().contains("moss-1.json"));
        assert!(requests.is_empty());
    }

    #[test]
    fn only_one_copy_makes_textures_at_a_time() {
        let assets = assets();
        let lock = Studio::open(assets.path()).unwrap().lock().unwrap();
        // The maximum is too low for anything, so this never gets as far as paying.
        let args = Args::parse_from(["game-assets", "--max-cost", "0"]);
        let error = run(&args, assets.path()).unwrap_err();
        assert!(error.contains("another copy"), "{error}");
        drop(lock);
        let error = run(&args, assets.path()).unwrap_err();
        assert!(error.contains("maximum"), "{error}");
    }

    /// A finished job with these entries in its result.
    fn result(entries: &str) -> (u16, String) {
        let body = format!(r#"{{"status": "succeeded", "result": {{{entries}}}}}"#);
        (200, body)
    }

    #[test]
    fn an_unusable_result_ends_the_run_and_is_kept() {
        for entries in [
            r#""base64_images": []"#,
            r#""base64_images": ["aGk=", "aGk="]"#,
            r#""base64_images": ["%%%"]"#,
            r#""base64_images": [], "output_urls": ["https://example.com/a.png"]"#,
            // Never understood, so the run waits for a better answer until time runs out.
            r#""base64_images": 5"#,
        ] {
            let assets = assets();
            let reply = result(entries);
            let replies = vec![quote(0.03), accepted(), reply.clone()];
            let more = vec![quote(0.03), accepted(), reply.clone()];
            let (first, count) = make(&assets, [replies, more].concat(), 100);
            assert_eq!(count, 1, "{entries}");

            let record = open_record(&assets).unwrap();
            let saved = record.path(&folder(&assets)).with_extension("reply");
            assert_eq!(fs::read_to_string(&saved).unwrap(), reply.1);
            let error = first.unwrap_err();
            assert!(error.contains(&saved.display().to_string()), "{error}");
            assert!(error.contains("24 hours"), "{error}");
        }
    }

    #[test]
    fn an_odd_reply_to_an_order_is_kept() {
        let assets = assets();
        for reply in [r#"{"task": "t-1"}"#, r#"{"task_id": "t/1"}"#] {
            let replies = vec![quote(0.03), (202, reply.into()), quote(0.03), accepted()];
            // The second time, the open request is sent again, without a quote.
            let replies = if open_record(&assets).is_some() {
                replies[1..].to_vec()
            } else {
                replies
            };
            let (result, count) = make(&assets, replies, 100);
            assert!(result.is_err());
            assert_eq!(count, 1);
            let error = open_record(&assets).unwrap().error.unwrap();
            assert!(error.contains(reply), "{error}");
        }
    }

    #[test]
    fn an_old_unusable_job_does_not_hold_up_other_textures() {
        let assets = assets();
        let unusable = || result(r#""base64_images": []"#);
        let (_, first) = make(&assets, vec![quote(0.03), accepted(), unusable()], 100);
        let replies = vec![
            unusable(),
            quote(0.03),
            accepted(),
            image(&checkers(), 0.03),
        ];
        let (result, second) = make(&assets, replies, 100);
        assert!(result.unwrap_err().contains("moss: not written"));
        assert_eq!((first, second), (1, 1));
        assert!(assets.path().join("textures/sand.png").exists());
        assert!(open_record(&assets).is_some());
    }

    #[test]
    fn an_unusable_resent_request_ends_the_run() {
        let assets = assets();
        make(&assets, vec![quote(0.03), lost()], 100).0.unwrap_err();
        let unusable = result(r#""base64_images": []"#);
        let replies = vec![accepted(), unusable, quote(0.03), accepted()];
        let (result, count) = make(&assets, replies, 100);
        assert!(result.is_err());
        assert_eq!(count, 1);
    }

    #[test]
    fn a_file_that_is_not_an_image_ends_the_run() {
        let assets = assets();
        let not_an_image = result(r#""base64_images": ["aGk="], "balance_cost": 0.03"#);
        let replies = vec![
            quote(0.03),
            accepted(),
            not_an_image,
            quote(0.03),
            accepted(),
        ];
        let (first, count) = make(&assets, replies, 100);
        assert!(first.unwrap_err().contains("unless you delete"));
        assert_eq!(count, 1);

        // The next run does not buy it again, and goes on to the other one.
        let replies = vec![quote(0.03), accepted(), image(&checkers(), 0.03)];
        let (second, requests) = make_all(&assets, replies, 100);
        assert!(second.unwrap_err().contains("moss: not written"));
        assert!(requests[0].contains("fine sand"));
        assert!(assets.path().join("textures/sand.png").exists());
    }

    #[test]
    fn an_image_that_could_not_be_written_is_finished_later_for_free() {
        let assets = assets();
        // A file where the folder should be.
        let finished = assets.path().join("textures");
        fs::write(&finished, "").unwrap();
        let one = || [quote(0.03), accepted(), image(&checkers(), 0.03)];
        let (first, count) = make(&assets, [one(), one()].concat(), 100);
        assert!(first.unwrap_err().contains("finish it for free"));
        assert_eq!(count, 1);
        assert_eq!(open_record(&assets).unwrap().actual_dollars, Some(0.03));

        fs::remove_file(&finished).unwrap();
        let (second, requests) = make_all(&assets, one().to_vec(), 100);
        second.unwrap();
        assert_eq!(requests.len(), 3);
        assert!(requests.iter().all(|request| !request.contains("moss")));
        assert!(finished.join("moss.png").exists());
        assert!(finished.join("sand.png").exists());
    }
}
