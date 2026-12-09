//! Conveniences for starting by double-click (mainly on Windows): open the
//! browser and keep the console window open on errors.

use std::io::IsTerminal;
use std::process::Command;

/// Failures are not fatal: the address is printed in the start banner anyway.
pub fn open_browser(url: &str) {
    match browser_command(url).spawn() {
        // Reap the child so no zombie process is left behind on Unix.
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(err) => eprintln!("Could not open the browser: {err}"),
    }
}

#[cfg(windows)]
fn browser_command(url: &str) -> Command {
    // rundll32 instead of "cmd /C start", so no shell interprets the address.
    let mut cmd = Command::new("rundll32");
    cmd.args(["url.dll,FileProtocolHandler", url]);
    cmd
}

#[cfg(target_os = "macos")]
fn browser_command(url: &str) -> Command {
    let mut cmd = Command::new("open");
    cmd.arg(url);
    cmd
}

#[cfg(not(any(windows, target_os = "macos")))]
fn browser_command(url: &str) -> Command {
    let mut cmd = Command::new("xdg-open");
    cmd.arg(url);
    cmd
}

/// When started by double-click, Windows closes the console window as soon as
/// the process ends, so an error message could never be read.
pub fn pause_before_exit() {
    if cfg!(windows) && std::io::stdin().is_terminal() {
        eprintln!("\nPress Enter to close");
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
    }
}
