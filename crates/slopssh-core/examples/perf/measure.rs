//! Measurements. Nothing here names an SSH type; see `ssh_adapter.rs`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use slopssh_core::local_terminal::profile::{ShellChoice, ShellProfile};
use slopssh_core::local_terminal::pty::LocalTerminalSession;
use slopssh_core::terminal::TerminalControl;
use tokio::sync::mpsc;

use crate::ssh_adapter::{Connection, Server, Terminal};

const TIMEOUT: Duration = Duration::from_secs(120);

fn variable(name: &str) -> Result<String> {
    std::env::var(name).with_context(|| format!("{name} is not set; use scripts/benchmarks/run.py"))
}

fn number(name: &str) -> Result<usize> {
    variable(name)?.parse().with_context(|| name.to_string())
}

/// Splits its own words so the typed command line cannot match the marker.
fn ready_command(rest: &str) -> String {
    format!("stty raw -echo; printf 'BENCH-%s\\n' READY; {rest}")
}
const READY: &[u8] = b"BENCH-READY\n";

/// Reads until `marker` and returns what followed it.
async fn wait_for(output: &mut mpsc::UnboundedReceiver<Vec<u8>>, marker: &[u8]) -> Result<Vec<u8>> {
    let mut seen = Vec::new();
    loop {
        let chunk = tokio::time::timeout(TIMEOUT, output.recv())
            .await
            .context("timed out waiting for the marker")?
            .context("terminal closed before the marker")?;
        seen.extend(chunk);
        if let Some(at) = seen.windows(marker.len()).position(|w| w == marker) {
            return Ok(seen.split_off(at + marker.len()));
        }
    }
}

/// Counts and hashes `length` bytes of output.
async fn receive(
    output: &mut mpsc::UnboundedReceiver<Vec<u8>>,
    mut pending: Vec<u8>,
    length: usize,
) -> Result<(usize, String)> {
    let mut hasher = Sha256::new();
    let mut received = 0;
    loop {
        let take = pending.len().min(length - received);
        hasher.update(&pending[..take]);
        received += take;
        if received == length {
            break;
        }
        match tokio::time::timeout(TIMEOUT, output.recv()).await {
            Ok(Some(chunk)) => pending = chunk,
            // Report what arrived; the digest will not match.
            Ok(None) | Err(_) => break,
        }
    }
    Ok((received, hex(&hasher.finalize())))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Deterministic bytes that no layer can compress away.
fn write_stream(path: &Path, length: usize) -> Result<String> {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut data = Vec::with_capacity(length + 8);
    while data.len() < length {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        data.extend_from_slice(&state.to_le_bytes());
    }
    data.truncate(length);
    std::fs::write(path, &data)?;
    Ok(hex(&Sha256::digest(&data)))
}

fn latency(samples: &[f64]) -> Value {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let percentile = |p: usize| {
        sorted
            .get((sorted.len() * p).div_ceil(100).saturating_sub(1))
            .copied()
    };
    json!({
        "count": sorted.len(),
        "p50_ms": percentile(50),
        "p95_ms": percentile(95),
        "max_ms": sorted.last(),
        "samples_ms": samples,
    })
}

fn shell(script: String) -> ShellProfile {
    ShellProfile {
        choice: ShellChoice::Custom,
        executable: "/bin/sh".into(),
        args: vec!["-c".into(), script],
        ..Default::default()
    }
}

fn local_session(
    script: String,
) -> Result<(LocalTerminalSession, mpsc::UnboundedReceiver<Vec<u8>>)> {
    let (sender, output) = mpsc::unbounded_channel();
    let control = Arc::new(TerminalControl::default());
    let acknowledge = control.clone();
    let session = LocalTerminalSession::new(
        &shell(script),
        80,
        24,
        control,
        move |data| {
            let bytes = data.len();
            let _ = sender.send(data);
            // Stands in for the frontend, so flow control never pauses.
            acknowledge.acknowledge(bytes);
        },
        |_| {},
    )?;
    Ok((session, output))
}

async fn local_echo(keystrokes: usize) -> Result<Value> {
    let (session, mut output) = local_session(ready_command("exec cat"))?;
    wait_for(&mut output, READY).await?;
    let mut samples = Vec::with_capacity(keystrokes);
    for index in 0..keystrokes {
        let key = [b'a' + (index % 26) as u8];
        let start = Instant::now();
        session.write(&key)?;
        let echo = tokio::time::timeout(TIMEOUT, output.recv())
            .await?
            .context("local shell closed")?;
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
        if echo != key {
            bail!("unexpected local echo");
        }
    }
    Ok(latency(&samples))
}

fn integrity(expected: &str, length: usize, got: (usize, String), seconds: f64) -> Value {
    json!({
        "expected_bytes": length,
        "received_bytes": got.0,
        "sha256_matches": got.1 == expected,
        "seconds": seconds,
    })
}

async fn local_output(path: &Path, length: usize, expected: &str) -> Result<Value> {
    let script = ready_command(&format!("cat '{}'; sleep 5", path.display()));
    let start = Instant::now();
    let (_session, mut output) = local_session(script)?;
    let pending = wait_for(&mut output, READY).await?;
    let got = receive(&mut output, pending, length).await?;
    Ok(integrity(
        expected,
        length,
        got,
        start.elapsed().as_secs_f64(),
    ))
}

async fn echo(terminal: &mut Terminal, keystrokes: usize) -> Result<Value> {
    let mut samples = Vec::with_capacity(keystrokes);
    for index in 0..keystrokes {
        let key = [b'a' + (index % 26) as u8];
        let start = Instant::now();
        terminal.write(&key)?;
        let reply = tokio::time::timeout(TIMEOUT, terminal.output.recv())
            .await?
            .context("remote shell closed")?;
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
        if reply != key {
            bail!("unexpected remote echo");
        }
    }
    Ok(latency(&samples))
}

async fn timed_transfers(
    connection: &Connection,
    scratch: &Path,
    size: usize,
    runs: usize,
) -> Result<Value> {
    let source = scratch.join("sftp-source");
    let expected = write_stream(&source, size)?;
    let remote = scratch.join("sftp-remote");
    let back = scratch.join("sftp-back");
    let files = connection.files()?;
    let mut results = Vec::new();
    for _ in 0..runs {
        let start = Instant::now();
        files.upload(&source, &remote).await?;
        let upload = start.elapsed().as_secs_f64();
        let start = Instant::now();
        files.download(&remote, &back).await?;
        let download = start.elapsed().as_secs_f64();
        let matches = hex(&Sha256::digest(std::fs::read(&back)?)) == expected;
        results.push(json!({
            "bytes": size,
            "upload_seconds": upload,
            "download_seconds": download,
            "sha256_matches": matches,
        }));
    }
    // The `sftp` reference run reuses the source and needs the room.
    std::fs::remove_file(remote)?;
    std::fs::remove_file(back)?;
    Ok(Value::Array(results))
}

async fn ssh(scratch: &Path, keystrokes: usize, output_bytes: usize) -> Result<Value> {
    let server = Server {
        port: variable("SLOP_BENCH_PORT")?.parse()?,
        username: variable("SLOP_BENCH_USER")?,
        key: PathBuf::from(variable("SLOP_BENCH_KEY")?),
        known_hosts: PathBuf::from(variable("SLOP_BENCH_KNOWN_HOSTS")?),
        fingerprint: variable("SLOP_BENCH_FINGERPRINT")?,
    };
    let connection = Connection::open(&server).await?;

    let mut terminal = connection.terminal().await?;
    terminal.write(format!("{}\r", ready_command("exec cat")).as_bytes())?;
    wait_for(&mut terminal.output, READY).await?;
    eprintln!("SSH echo, idle");
    let idle = echo(&mut terminal, keystrokes).await?;

    // Keep a transfer running on the same connection while typing.
    eprintln!("SSH echo, during transfer");
    let source = scratch.join("load-source");
    write_stream(&source, 32 * 1024 * 1024)?;
    let remote = scratch.join("load-remote");
    let files = connection.files()?;
    let done = std::sync::atomic::AtomicBool::new(false);
    let load = async {
        let mut completed = 0_u32;
        while !done.load(std::sync::atomic::Ordering::Relaxed) {
            files.upload(&source, &remote).await?;
            completed += 1;
        }
        anyhow::Ok(completed)
    };
    let typing = async {
        let result = echo(&mut terminal, keystrokes).await;
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        result
    };
    let (completed, mut loaded) = tokio::try_join!(load, typing)?;
    loaded["transfers_of_32_mib"] = json!(completed);
    std::fs::remove_file(source)?;
    std::fs::remove_file(remote)?;

    eprintln!("SSH output integrity");
    let stream = scratch.join("output-stream");
    let expected = write_stream(&stream, output_bytes)?;
    let mut terminal = connection.terminal().await?;
    let command = ready_command(&format!("cat '{}'", stream.display()));
    let start = Instant::now();
    terminal.write(format!("{command}\r").as_bytes())?;
    let pending = wait_for(&mut terminal.output, READY).await?;
    let got = receive(&mut terminal.output, pending, output_bytes).await?;
    let output = integrity(&expected, output_bytes, got, start.elapsed().as_secs_f64());
    std::fs::remove_file(stream)?;

    eprintln!("SFTP throughput");
    let sftp = timed_transfers(
        &connection,
        scratch,
        number("SLOP_BENCH_SFTP_MIB")? * 1024 * 1024,
        number("SLOP_BENCH_RUNS")?,
    )
    .await?;

    Ok(json!({
        "echo_idle": idle,
        "echo_during_transfer": loaded,
        "output": output,
        "sftp": sftp,
    }))
}

pub async fn run() -> Result<()> {
    let scratch = PathBuf::from(variable("SLOP_BENCH_SCRATCH")?);
    let report = PathBuf::from(variable("SLOP_BENCH_REPORT")?);
    let keystrokes = number("SLOP_BENCH_KEYSTROKES")?;
    let output_bytes = number("SLOP_BENCH_OUTPUT_MIB")? * 1024 * 1024;

    eprintln!("Local PTY echo");
    let echo = local_echo(keystrokes).await?;
    eprintln!("Local PTY output integrity");
    let stream = scratch.join("local-stream");
    let expected = write_stream(&stream, output_bytes)?;
    let output = local_output(&stream, output_bytes, &expected).await?;
    let mut results = json!({ "local": { "echo": echo, "output": output } });

    if std::env::var_os("SLOP_BENCH_PORT").is_some() {
        results["ssh"] = ssh(&scratch, keystrokes, output_bytes).await?;
    }
    std::fs::write(report, serde_json::to_vec_pretty(&results)?)?;
    Ok(())
}
