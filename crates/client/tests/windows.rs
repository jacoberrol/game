//! Plays in a real window, for what can only go wrong on Windows.
#![cfg(windows)]

use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::thread::sleep;
use std::time::{Duration, Instant};

use rusqlite::Connection;

/// Tests wait for each other with this, because keys go to the newest window, and the time counts.
static SCREEN: Mutex<()> = Mutex::new(());

/// A command that puts what is on the screen into `$picture`.
const SCREENSHOT: &str = "Add-Type -AssemblyName System.Drawing, System.Windows.Forms
$screen = [Windows.Forms.Screen]::PrimaryScreen.Bounds
$picture = New-Object Drawing.Bitmap $screen.Width, $screen.Height
$drawing = [Drawing.Graphics]::FromImage($picture)
function Take-Picture {
    $drawing.CopyFromScreen($screen.Location, [Drawing.Point]::Empty, $screen.Size)
}";

/// The one that was just built, unless the variable names another, such as that of a zip file.
fn program() -> OsString {
    std::env::var_os("GAME_PROGRAM").unwrap_or(env!("CARGO_BIN_EXE_game-client").into())
}

#[test]
fn the_program_says_its_version() {
    let output = Command::new(program()).arg("--version").output().unwrap();

    let version = concat!("game-client ", env!("CARGO_PKG_VERSION"));
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), version);
}

#[test]
fn without_a_terminal_an_error_is_shown_in_a_window() {
    let _screen = SCREEN.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = tempfile::TempDir::new().unwrap();
    // Another system has this one.
    let graphics = [("WGPU_BACKEND", "metal")];
    for (options, variables, shown) in [
        ("", &graphics[..], "The game found no graphics device"),
        ("--wrong", &[], "unexpected argument '--wrong'"),
        (
            "--version",
            &[],
            concat!("game-client ", env!("CARGO_PKG_VERSION")),
        ),
    ] {
        let game = Opened::new(options, folder.path(), variables);
        game.wait_for_text(shown);
        game.close();
        game.wait_for_end();
    }
}

#[test]
fn playing_alone_needs_no_terminal() {
    let _screen = SCREEN.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = tempfile::TempDir::new().unwrap();
    let kept = folder.path().join("game-client");
    let bars = || fs::read_dir(kept.join("bars")).is_ok_and(|files| files.count() > 0);

    let game = Opened::new("", folder.path(), &[]);
    game.wait_for_page();
    // From the address to the last button.
    game.press(&["{TAB}", "{TAB}", "{TAB}", "{TAB}", " "]);
    game.wait_until("play", bars);
    game.close();
    game.wait_for_end();

    let world = Connection::open(kept.join("world.db")).unwrap();
    let sql = "SELECT count(*) FROM players";
    assert_eq!(world.query_row(sql, [], |row| row.get::<_, i64>(0)), Ok(1));
}

#[test]
fn without_a_terminal_a_window_says_if_the_world_is_not_saved() {
    let _screen = SCREEN.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = tempfile::TempDir::new().unwrap();
    let path = folder.path().join("world.db");
    let bars = folder.path().join("game-client/bars");

    // There is always something to save while people walk around.
    let options = format!("--solo --people 3 --world {}", path.display());
    let game = Opened::new(&options, folder.path(), &[]);
    game.wait_until("play", || bars.exists());
    let world = Connection::open(&path).unwrap();
    world.busy_timeout(Duration::from_secs(20)).unwrap();
    // Now nobody else can write to it.
    world.execute_batch("BEGIN IMMEDIATE").unwrap();
    game.close();
    game.wait_for_text("NOT SAVED");
    game.take_picture("not-saved.png");
    game.close();
    game.wait_for_end();
}

/// Prints how long the player waits. The compiler of Windows would take more than a minute for the
/// program that players get.
#[test]
fn the_first_pictures_come_soon() {
    let _screen = SCREEN.lock().unwrap_or_else(PoisonError::into_inner);
    // The main button of the page, and grass. A world with a date of its own starts at noon.
    let button =
        "$c.R -gt 240 -and $c.G -gt 195 -and $c.G -lt 220 -and $c.B -gt 105 -and $c.B -lt 140";
    let grass = "$c.G -gt $c.R + 10 -and $c.G -gt $c.B + 40";
    for (what, options, color, least) in [
        ("page", "", button, 20),
        (
            "world",
            "-ArgumentList '--solo --start-date 06-21'",
            grass,
            300,
        ),
    ] {
        let folder = tempfile::TempDir::new().unwrap();
        let script = format!(
            "{SCREENSHOT}
            $clock = [Diagnostics.Stopwatch]::StartNew()
            $game = Start-Process $env:GAME -PassThru {options}
            do {{
                Take-Picture
                $seconds = $clock.Elapsed.TotalSeconds
                $count = 0
                for ($x = 0; $x -lt $screen.Width; $x += 16) {{
                    for ($y = 0; $y -lt $screen.Height; $y += 16) {{
                        $c = $picture.GetPixel($x, $y)
                        if ({color}) {{ $count++ }}
                    }}
                }}
            }} while ($count -lt {least} -and $seconds -lt 120)
            $game.Id
            $seconds.ToString([Globalization.CultureInfo]::InvariantCulture)"
        );
        let mut command = powershell(&script);
        command.env("GAME", program()).env("APPDATA", folder.path());
        let printed = output(command);
        let (id, seconds) = printed.split_once(char::is_whitespace).unwrap();
        let game = Opened { id: id.to_owned() };
        game.take_picture(&format!("first-{what}.png"));
        game.close();
        game.wait_for_end();
        let seconds: f64 = seconds.trim().parse().unwrap();
        println!("the first picture of the {what} came after {seconds:.1} s");
        assert!(seconds < 30.0, "{what}: {seconds} s");
    }
}

#[test]
fn the_compiler_of_windows_draws_if_the_better_one_cannot_be_loaded() {
    let _screen = SCREEN.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = tempfile::TempDir::new().unwrap();
    let picture = folder.path().join("lantern.png");
    let output = Command::new(program())
        .args(["--preview", "lantern", "--screenshot"])
        .arg(&picture)
        // This one is in a file that is not there.
        .env("WGPU_DX12_COMPILER", "dxc")
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert!(picture.exists());
}

/// The game, opened like with a double click: without a terminal, and with no way to print.
struct Opened {
    id: String,
}

impl Opened {
    fn new(options: &str, app_data: &Path, variables: &[(&str, &str)]) -> Self {
        let options = match options {
            "" => String::new(),
            options => format!("-ArgumentList '{options}'"),
        };
        let script = format!("(Start-Process $env:GAME -PassThru {options}).Id");
        let mut command = powershell(&script);
        command.env("GAME", program()).env("APPDATA", app_data);
        command.envs(variables.iter().copied());
        let id = output(command);
        assert!(id.parse::<u32>().is_ok(), "{id}");
        Self { id }
    }

    /// Waits for a window that shows this.
    fn wait_for_text(&self, text: &str) {
        let script = format!(
            "Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
            $window = (Get-Process -Id {}).MainWindowHandle
            if ($window -ne 0) {{
                $window = [Windows.Automation.AutomationElement]::FromHandle($window)
                $all = [Windows.Automation.Condition]::TrueCondition
                $window.FindAll('Descendants', $all) | ForEach-Object {{ $_.Current.Name }}
            }}",
            self.id
        );
        self.wait_until(text, || output(powershell(&script)).contains(text));
    }

    /// Waits until the first page is drawn, which takes long while the shaders are compiled.
    fn wait_for_page(&self) {
        let script = format!("(Get-Process -Id {}).Responding", self.id);
        // The window does not answer meanwhile.
        sleep(Duration::from_secs(5));
        self.wait_until("respond", || output(powershell(&script)) == "True");
        sleep(Duration::from_secs(5));
        self.take_picture("page.png");
    }

    fn wait_until(&self, what: &str, is_true: impl Fn() -> bool) {
        let start = Instant::now();
        while !is_true() {
            if start.elapsed() > Duration::from_secs(120) {
                self.take_picture("failed.png");
                panic!("the game does not show or do this: {what}");
            }
            sleep(Duration::from_millis(100));
        }
    }

    fn press(&self, keys: &[&str]) {
        let mut script = format!(
            "$shell = New-Object -ComObject WScript.Shell
            $shell.AppActivate({})",
            self.id
        );
        for key in keys {
            script += &format!("\nStart-Sleep 1; $shell.SendKeys('{key}')");
        }
        output(powershell(&script));
    }

    /// Asks the window to close.
    fn close(&self) {
        let mut close = Command::new("taskkill");
        close.args(["/PID", &self.id]);
        output(close);
    }

    fn wait_for_end(&self) {
        let script = format!(
            "Wait-Process -Id {} -Timeout 60 -ErrorAction SilentlyContinue
            @(Get-Process -Id {} -ErrorAction SilentlyContinue).Count",
            self.id, self.id
        );
        assert_eq!(output(powershell(&script)), "0", "the game is still open");
    }

    /// Keeps a picture of the whole screen in `target/tmp`, to look at it.
    fn take_picture(&self, name: &str) {
        let script = format!("{SCREENSHOT}\nTake-Picture\n$picture.Save($env:PICTURE)");
        let mut command = powershell(&script);
        command.env("PICTURE", Path::new(env!("CARGO_TARGET_TMPDIR")).join(name));
        output(command);
    }
}

impl Drop for Opened {
    /// Leaves no game open if a test fails.
    fn drop(&mut self) {
        let mut kill = Command::new("taskkill");
        let _ = kill.args(["/F", "/PID", &self.id]).output();
    }
}

fn powershell(script: &str) -> Command {
    let mut command = Command::new("powershell");
    command.args(["-NoProfile", "-Command", script]);
    command
}

/// Runs a command to its end, and returns what it prints.
fn output(mut command: Command) -> String {
    let output = command.output().unwrap();
    assert!(output.status.success(), "{command:?} {output:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

#[test]
fn a_solo_game_is_saved_and_opened_again() {
    let _screen = SCREEN.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = tempfile::TempDir::new().unwrap();
    let folder = folder.path().join("Zoë's games 世界");
    fs::create_dir(&folder).unwrap();
    let world = folder.join("my world ж.db");

    play(&world, &folder, &["--name", "Ann", "--seed", "7"], 1);
    play(&world, &folder, &["--name", "Ben"], 2);

    let world = Connection::open(&world).unwrap();
    let count = |sql| world.query_row(sql, [], |row| row.get::<_, i64>(0));
    assert_eq!(count("SELECT seed FROM world"), Ok(7));
    assert_eq!(count("SELECT count(*) FROM players"), Ok(2));
}

/// Plays until there are `bars` files of bars in the folder for application data, which each player
/// gets after joining. Then closes the window.
fn play(world: &Path, app_data: &Path, options: &[&str], bars: usize) {
    let mut client = Command::new(program())
        .args(["--solo", "--world"])
        .arg(world)
        .args(options)
        .env("APPDATA", app_data)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let kept = app_data.join("game-client").join("bars");
    let start = Instant::now();
    let has_joined = || fs::read_dir(&kept).is_ok_and(|files| files.count() >= bars);
    // Without a graphics card, it takes about 10 seconds.
    while !has_joined() && start.elapsed() < Duration::from_secs(120) {
        sleep(Duration::from_millis(100));
    }
    let joined = has_joined();
    // Without /F, it asks the window to close.
    let id = client.id().to_string();
    let mut close = Command::new("taskkill");
    let closed = close.args(["/PID", &id]).output().unwrap();
    let start = Instant::now();
    while client.try_wait().unwrap().is_none() && start.elapsed() < Duration::from_secs(30) {
        sleep(Duration::from_millis(100));
    }
    // Does nothing if it has ended.
    let _ = client.kill();
    let output = client.wait_with_output().unwrap();

    assert!(joined, "{output:?}");
    assert_eq!(output.status.code(), Some(0), "{closed:?} {output:?}");
    // The computers of GitHub have no sound device, and the game goes on without one.
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("there is no sound"), "{said}");
}
