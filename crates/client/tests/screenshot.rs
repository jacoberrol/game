//! Runs the client program.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::BufReader;
use std::ops::Range;
use std::path::Path;
use std::process::Command;

/// The one that was just built, unless the variable names another, such as that of a zip file.
fn program() -> OsString {
    std::env::var_os("GAME_PROGRAM").unwrap_or(env!("CARGO_BIN_EXE_game-client").into())
}

#[test]
fn screenshot_fails_without_a_graphics_device() {
    let path = std::env::temp_dir().join(format!("game-screenshot-{}.png", std::process::id()));

    let output = Command::new(program())
        .arg("--screenshot")
        .arg(&path)
        // Another system has this one, so no device is found even on a machine that has one.
        .env("WGPU_BACKEND", if cfg!(windows) { "metal" } else { "dx12" })
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(stderr.contains("no graphics device"), "{stderr}");
    assert!(!path.exists());
}

/// Shows only that nothing large is missing. The picture stays in `target/tmp`, to look at it.
#[test]
#[cfg_attr(not(windows), ignore = "needs a graphics device")]
fn a_picture_has_sky_land_outlines_and_the_bar() {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("picture.png");
    // One from an earlier run must not be taken for this one.
    let _ = fs::remove_file(&path);
    let output = Command::new(program())
        .args(["--building", "0.5", "--screenshot"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");

    let file = BufReader::new(File::open(&path).unwrap());
    let mut reader = png::Decoder::new(file).read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    assert_eq!((info.width, info.height), (1920, 1080));
    assert_eq!(info.color_type, png::ColorType::Rgba);
    // How many percent of the pixels in some columns and rows have such a color.
    let percent = |columns: Range<usize>, rows: Range<usize>, has: fn(i32, i32, i32) -> bool| {
        let all = columns.len() * rows.len();
        let found = rows.flat_map(|y| columns.clone().map(move |x| (y * 1920 + x) * 4));
        let found = found.filter(|&at| {
            let [red, green, blue] = [0, 1, 2].map(|part| i32::from(pixels[at + part]));
            has(red, green, blue)
        });
        found.count() * 100 / all
    };
    let sky = percent(800..1100, 0..60, |red, _, blue| blue > 180 && blue > red);
    let land = percent(0..1920, 650..900, |red, green, blue| {
        green > red && green > blue + 20
    });
    let outlines = percent(0..600, 750..1000, |red, green, blue| {
        red + green + blue < 200
    });
    let bar = percent(620..1300, 990..1060, |red, green, blue| {
        red > 220 && red > green && green > blue
    });
    let text = percent(745..835, 950..972, |red, green, blue| {
        red + green + blue < 300
    });
    let found = format!("sky {sky}, land {land}, outlines {outlines}, bar {bar}, text {text}");
    println!("{found}");
    assert!(
        sky > 90 && land > 50 && outlines > 1 && bar > 40 && text > 5,
        "{found}"
    );
}

#[test]
fn people_need_a_solo_game_and_a_number_up_to_20() {
    for (options, reason) in [
        (&["--people", "12"][..], "--solo"),
        (&["--solo", "--people", "0"], "1..=20"),
        (&["--solo", "--people", "21"], "1..=20"),
    ] {
        let output = Command::new(program()).args(options).output().unwrap();

        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(stderr.contains(reason), "{stderr}");
    }
}
