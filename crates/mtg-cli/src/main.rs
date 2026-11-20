//! `mtg` command-line interface.
mod commands;
mod run;
mod serve;

fn main() {
    if let Err(e) = commands::run() {
        eprintln!("error: {e:#}");
        if commands::started_plain() {
            // Started by double-click: keep the window open so the message can be read.
            eprintln!("Press Enter to close.");
            let _ = std::io::stdin().read_line(&mut String::new());
        }
        std::process::exit(1);
    }
}
