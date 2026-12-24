//! Turns the prompts in `assets/manifest.toml` into finished textures.
//!
//! Without `--max-cost` it only shows what it would make and the estimated cost.

mod manifest;
mod picture;
mod provider;
mod retro_diffusion;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use clap::Parser;
use serde::Serialize;

use manifest::Texture;
use picture::Picture;
use provider::{ImageRequest, Provider, Usd};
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
    let chosen = studio.choose(&args.names, |texture| {
        !studio.finished_path(&texture.name).exists()
    })?;
    if chosen.is_empty() {
        println!("Every texture is finished. Name one to make it again.");
        return studio.write_sheet();
    }
    let estimate = LISTED_PRICE.times(chosen.len());
    let names: Vec<_> = chosen.iter().map(|t| t.name.as_str()).collect();
    println!(
        "{} images from {NAME}, about {estimate}: {}",
        chosen.len(),
        names.join(", ")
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

/// Saved next to each raw image, starting before the request is sent.
#[derive(Serialize)]
struct Record<'a> {
    provider: &'a str,
    texture: &'a str,
    prompt: &'a str,
    request_id: &'a str,
    quoted_dollars: f64,
    job: Option<String>,
    actual_dollars: Option<f64>,
    error: Option<String>,
}

/// What to do when there is no raw image to finish.
enum OnMissing {
    /// When paying: the next request would likely fail too, and may cost money.
    Stop,
    Continue,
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

    /// Pays for and finishes each texture. Stops at the first one the provider fails to
    /// deliver; running again continues from there.
    fn make(
        &self,
        textures: &[&Texture],
        provider: &dyn Provider,
        max_cost: Usd,
    ) -> Result<(), String> {
        let mut spent = Usd::default();
        let result = self.finish_all(textures, OnMissing::Stop, |texture| {
            self.generate(texture, provider, max_cost, &mut spent)
        });
        println!("Spent {spent}.");
        result
    }

    /// Saves a new raw image and adds its cost to `spent`.
    fn generate(
        &self,
        texture: &Texture,
        provider: &dyn Provider,
        max_cost: Usd,
        spent: &mut Usd,
    ) -> Result<Vec<u8>, String> {
        let request = ImageRequest {
            prompt: &texture.prompt,
            transparent: texture.transparent,
        };
        let quote = provider.quote(&request)?;
        if *spent + quote > max_cost {
            return Err(format!(
                "it costs {quote}, which would pass the maximum of {max_cost}"
            ));
        }

        let folder = self.raw.join(NAME);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| error.to_string())?;
        let request_id = format!("{}-{}", texture.name, now.as_millis());
        let details = folder.join(format!("{request_id}.json"));
        let save = |record: &Record| {
            let text = serde_json::to_string_pretty(record).map_err(|error| error.to_string())?;
            write(&details, text.as_bytes())
        };
        let mut record = Record {
            provider: NAME,
            texture: &texture.name,
            prompt: &texture.prompt,
            request_id: &request_id,
            quoted_dollars: quote.dollars(),
            job: None,
            actual_dollars: None,
            error: None,
        };
        save(&record)?;
        let result = provider.generate(&request, &request_id, &mut |job| {
            record.job = Some(job.into());
            // The image is already being paid for, so keep going to receive it.
            if let Err(error) = save(&record) {
                eprintln!("warning: could not save job {job}: {error}");
            }
        });
        match result {
            Ok(image) => {
                *spent = *spent + image.cost;
                println!("{}: made for {}", texture.name, image.cost);
                write(&folder.join(format!("{request_id}.png")), &image.png)?;
                record.actual_dollars = Some(image.cost.dollars());
                save(&record)?;
                Ok(image.png)
            }
            Err(error) => {
                // It may have been charged, so count it.
                *spent = *spent + quote;
                record.error = Some(error.clone());
                save(&record)?;
                Err(format!(
                    "{error} (up to {quote} may have been charged; see {})",
                    details.display()
                ))
            }
        }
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
        self.finish_all(&chosen, OnMissing::Continue, |texture| {
            self.newest_raw(&texture.name)
        })
    }

    /// The last raw image made for a texture.
    fn newest_raw(&self, name: &str) -> Result<Vec<u8>, String> {
        let folder = self.raw.join(NAME);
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

    /// Finishes each texture from the raw image `source` gives, then draws the sheet. An image
    /// that cannot be finished is reported and skipped.
    fn finish_all(
        &self,
        textures: &[&Texture],
        on_missing: OnMissing,
        mut source: impl FnMut(&Texture) -> Result<Vec<u8>, String>,
    ) -> Result<(), String> {
        let mut problems = Vec::new();
        for texture in textures {
            let name = &texture.name;
            let raw = match source(texture) {
                Ok(raw) => raw,
                Err(error) => match on_missing {
                    OnMissing::Stop => {
                        problems.push(format!("{name}: {error}; stopped here"));
                        break;
                    }
                    OnMissing::Continue => {
                        problems.push(format!("{name}: {error}"));
                        continue;
                    }
                },
            };
            match self.finish(texture, &raw) {
                Ok(()) => println!("{name}: finished"),
                Err(error) => problems.push(format!("{name}: not written: {error}")),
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

    fn finish(&self, texture: &Texture, raw: &[u8]) -> Result<(), String> {
        let small = picture::shrink(&Picture::decode(raw)?)?;
        let matched = picture::match_palette(&small, &self.palette, texture.transparent)?;
        if texture.tiles {
            picture::check_tiling(&matched)?;
        }
        write(&self.finished_path(&texture.name), &matched.encode()?)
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

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    path.parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::write(path, bytes))
        .map_err(|error| format!("{}: {error}", path.display()))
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

    fn make(
        assets: &TempDir,
        replies: Vec<(u16, String)>,
        max: u64,
    ) -> (Result<(), String>, usize) {
        let studio = Studio::open(assets.path()).unwrap();
        let (provider, requests) = stand_in::start(replies);
        let result = studio.make(
            &studio.choose(&[], |_| true).unwrap(),
            &provider,
            Usd::from_cents(max),
        );
        let requests = requests.lock().unwrap();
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
        assert!(!assets.path().join("raw").exists());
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
        assert!(
            result
                .unwrap_err()
                .contains("moss: not written: it does not tile")
        );
        assert!(!assets.path().join("textures/moss.png").exists());
        assert!(assets.path().join("textures/sand.png").exists());

        // The manifest can allow it, and the paid image is still there to use.
        let manifest = MANIFEST.replacen("prompt", "tiles = false\nprompt", 1);
        fs::write(assets.path().join("manifest.toml"), manifest).unwrap();
        let args = Args::parse_from(["game-assets", "--reuse-raw"]);
        run(&args, assets.path()).unwrap();
        assert!(assets.path().join("textures/moss.png").exists());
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
        assert!(error.contains("moss: it has no raw image"), "{error}");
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
        let manifest = MANIFEST.replacen("prompt", "transparent = true\nprompt", 1);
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
}
