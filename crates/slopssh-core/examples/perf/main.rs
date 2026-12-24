//! Headless measurements of the core parts of the performance budget.
//! Run through `scripts/benchmarks/run.py`, which starts the SSH server,
//! builds this in release mode and records the reference client.

#[cfg(unix)]
mod measure;
#[cfg(unix)]
mod ssh_adapter;

#[cfg(unix)]
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    measure::run().await
}

#[cfg(not(unix))]
fn main() {
    eprintln!("The benchmarks need a Unix PTY and OpenSSH server.");
    std::process::exit(2);
}
