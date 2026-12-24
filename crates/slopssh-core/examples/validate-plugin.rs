//! Applies the app's activation checks to one plugin directory.
//!
//! cargo run -p slopssh-core --features plugins --example validate-plugin -- DIR

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let Some(directory) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: validate-plugin <plugin directory>");
        return ExitCode::from(2);
    };
    match slopssh_core::plugin::validate_package(&directory) {
        Ok(manifest) => {
            println!("{} {} is valid", manifest.id, manifest.version);
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{}: {error}", directory.display());
            ExitCode::FAILURE
        }
    }
}
