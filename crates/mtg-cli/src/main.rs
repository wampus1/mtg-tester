//! `mtg` command-line interface.
mod commands;
mod run;

fn main() {
    if let Err(e) = commands::run() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}
