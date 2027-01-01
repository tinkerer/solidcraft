//! Prints the sample tank factory run as markdown (pasted into docs/game-engine/wiki/erp.md).
#![allow(clippy::print_stdout, clippy::print_stderr)]

fn main() {
    match solidcraft_game_erp::sample::sample_report() {
        Ok(s) => print!("{s}"),
        Err(e) => {
            eprintln!("sample run failed: {e}");
            std::process::exit(1);
        }
    }
}
