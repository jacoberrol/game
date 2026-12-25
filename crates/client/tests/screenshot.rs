//! Runs the client program. Must not need a graphics device.

use std::process::Command;

#[test]
fn screenshot_fails_without_a_graphics_device() {
    let path = std::env::temp_dir().join(format!("game-screenshot-{}.png", std::process::id()));

    let output = Command::new(env!("CARGO_BIN_EXE_game-client"))
        .arg("--screenshot")
        .arg(&path)
        // Only exists on Windows, so no device is found even on a machine that has one.
        .env("WGPU_BACKEND", "dx12")
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(stderr.contains("no graphics device"), "{stderr}");
    assert!(!path.exists());
}

#[test]
fn people_need_a_solo_game_and_a_number_up_to_20() {
    for (options, reason) in [
        (&["--people", "12"][..], "--solo"),
        (&["--solo", "--people", "0"], "1..=20"),
        (&["--solo", "--people", "21"], "1..=20"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_game-client"))
            .args(options)
            .output()
            .unwrap();

        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(stderr.contains(reason), "{stderr}");
    }
}
