//! `cargo arf`, the counterpart of `cargo fmt`.

#[path = "../cli/mod.rs"]
mod cli;

fn main() -> std::process::ExitCode {
    cli::main(cli::cargo_arf)
}
