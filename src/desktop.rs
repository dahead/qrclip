//! Komfort fuer den Start per Doppelklick (vor allem unter Windows):
//! Browser oeffnen und das Konsolenfenster bei Fehlern offen halten.

use std::io::IsTerminal;
use std::process::Command;

/// Oeffnet die Adresse im Standardbrowser. Fehlschlaege sind nicht fatal,
/// die Adresse steht ohnehin im Startbanner.
pub fn open_browser(url: &str) {
    match browser_command(url).spawn() {
        // Auf das Kind warten, damit unter Unix kein Zombie-Prozess zurueckbleibt.
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(err) => eprintln!("Browser konnte nicht geoeffnet werden: {err}"),
    }
}

#[cfg(windows)]
fn browser_command(url: &str) -> Command {
    // rundll32 statt "cmd /C start", damit keine Shell die Adresse interpretiert.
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

/// Per Doppelklick gestartet schliesst Windows das Konsolenfenster sofort,
/// sobald der Prozess endet; eine Fehlermeldung waere dann nie lesbar.
pub fn pause_before_exit() {
    if cfg!(windows) && std::io::stdin().is_terminal() {
        eprintln!("\nMit Enter schliessen");
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
    }
}
