//! `mtg` command-line interface.
mod commands;
mod run;
mod serve;

fn main() {
    if let Err(e) = commands::run() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}
