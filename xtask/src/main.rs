//! Project chores, written in Rust so the repo needs no other tools.
//!
//!   cargo xtask measure    memory and idle CPU of running programs.

mod measure;

fn main() {
    let mut args = std::env::args().skip(1);
    let result = match args.next().as_deref() {
        Some("measure") => measure::measure(&args.collect::<Vec<_>>()),
        _ => Err("usage: cargo xtask measure".into()),
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
