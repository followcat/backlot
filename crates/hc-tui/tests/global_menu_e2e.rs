//! The compiled `hc-tui` in a PTY: a host mouse press on the sidebar
//! footer's `menu` launcher opens the global command menu above it.
//! Host-level coverage for the click the unit tests dispatch directly.
#![cfg(unix)]

#[path = "common/pty.rs"]
mod pty;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hc_vt::Vt;
use pty::{POLL, Pty, screen};

mod support;

use support::TestDir;

const COLS: u16 = 120;
const ROWS: u16 = 34;
const DEADLINE: Duration = Duration::from_secs(10);

struct ScratchEnv {
    root: TestDir,
}

impl ScratchEnv {
    fn new() -> Self {
        // Short root: the resolved socket under it must fit `sun_path`,
        // which `$TMPDIR` overrides in some runner environments do not.
        let root = TestDir::new_in(Path::new("/tmp"), "hctui-menu");
        for dir in ["home", "state", "config", "data", "runtime", "bin", "work"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        Self { root }
    }
}

/// A fake `hc` that exits at once: the run draws its chrome without a
/// core and never starts a real one.
fn fake_hc(scratch: &ScratchEnv) {
    let script = scratch.root.join("bin").join("hc");
    fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
}

fn spawn_tui(scratch: &ScratchEnv) -> Pty {
    let env = vec![
        (
            "PATH".to_string(),
            format!("{}:/usr/bin:/bin", scratch.root.join("bin").display()),
        ),
        ("TERM".to_string(), "xterm-256color".to_string()),
        (
            "HOME".to_string(),
            scratch.root.join("home").display().to_string(),
        ),
        (
            "XDG_STATE_HOME".to_string(),
            scratch.root.join("state").display().to_string(),
        ),
        (
            "XDG_CONFIG_HOME".to_string(),
            scratch.root.join("config").display().to_string(),
        ),
        (
            "XDG_DATA_HOME".to_string(),
            scratch.root.join("data").display().to_string(),
        ),
        (
            "XDG_RUNTIME_DIR".to_string(),
            scratch.root.join("runtime").display().to_string(),
        ),
        ("HC_SESSION".to_string(), "hctui-menu".to_string()),
    ];
    Pty::spawn(
        &PathBuf::from(env!("CARGO_BIN_EXE_hc-tui")),
        &[],
        &env,
        &scratch.root.join("work"),
        COLS,
        ROWS,
    )
}

fn until_screen(pty: &Pty, vt: &mut Vt, pred: impl Fn(&str) -> bool, what: &str) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        pty.pump(vt);
        let text = screen(vt);
        if pred(&text) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}; screen was:\n{text}"
        );
        std::thread::sleep(POLL);
    }
}

/// SGR left press and release at a 0-based screen cell.
fn click(pty: &Pty, col: u16, row: u16) {
    let press = format!("\x1b[<0;{};{}M", col + 1, row + 1);
    let release = format!("\x1b[<0;{};{}m", col + 1, row + 1);
    pty.type_keys(press.as_bytes());
    pty.type_keys(release.as_bytes());
}

/// The footer row's `menu` cell: the last `menu` run on a row that
/// also carries the `new` row label.
fn launcher_cell(screen: &str) -> Option<(u16, u16)> {
    for (row, line) in screen.lines().enumerate() {
        let Some(col) = line.rfind("menu") else {
            continue;
        };
        if line.trim_start().starts_with("new") && !line.contains("keybinds") {
            return Some((col as u16, row as u16));
        }
    }
    None
}

fn detach_and_wait(pty: &mut Pty, vt: &mut Vt) -> std::process::ExitStatus {
    pty.type_keys(b"\x02q");
    let deadline = Instant::now() + DEADLINE;
    loop {
        pty.pump(vt);
        match pty.child.try_wait().expect("try_wait") {
            Some(status) => return status,
            None => {
                assert!(
                    Instant::now() < deadline,
                    "hc-tui did not exit after detach; screen:\n{}",
                    screen(vt)
                );
                std::thread::sleep(POLL);
            }
        }
    }
}

#[test]
fn a_footer_launcher_click_opens_the_global_menu() {
    let scratch = ScratchEnv::new();
    fake_hc(&scratch);
    let mut pty = spawn_tui(&scratch);
    let mut vt = Vt::new(COLS, ROWS, 4096);
    until_screen(
        &pty,
        &mut vt,
        |text| launcher_cell(text).is_some(),
        "the footer launcher",
    );
    // The host input path is timing-sensitive right after spawn: a
    // press that lands before the shell finishes its first frames can
    // be swallowed without any visible effect, which is a host-environ-
    // ment artifact, not the feature — the unit tests pin single-press
    // precision. Re-press on a slow cadence until the menu opens; a
    // press that toggles an already-open menu shut is ruled out by the
    // one-second window being long enough for the open menu to draw.
    let (_, launcher_row) = launcher_cell(&screen(&vt)).expect("launcher cell");
    let deadline = Instant::now() + DEADLINE;
    let mut clicks = 0u32;
    let mut last_click = Instant::now() - Duration::from_secs(2);
    let opened = loop {
        pty.pump(&mut vt);
        let text = screen(&vt);
        if text.contains("settings") && text.contains("keybinds") {
            break true;
        }
        if Instant::now() >= deadline {
            break false;
        }
        if last_click.elapsed() >= Duration::from_secs(1)
            && let Some((col, row)) = launcher_cell(&text)
        {
            click(&pty, col, row);
            clicks += 1;
            last_click = Instant::now();
        }
        std::thread::sleep(POLL);
    };
    assert!(
        opened,
        "the menu never opened after {clicks} launcher presses; screen:\n{}",
        screen(&vt)
    );
    let text = screen(&vt);
    let menu_row = text
        .lines()
        .position(|line| line.contains("keybinds"))
        .expect("menu row");
    assert!(
        (menu_row as u16) < launcher_row,
        "the menu opens above the footer; screen:\n{text}"
    );
    // Esc closes the menu — an open overlay owns the prefix chord, so
    // detach needs the shell back first.
    pty.type_keys(b"\x1b");
    until_screen(
        &pty,
        &mut vt,
        |text| !text.contains("keybinds"),
        "the closed menu",
    );
    assert!(detach_and_wait(&mut pty, &mut vt).success());
}
