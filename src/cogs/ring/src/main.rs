//! cog-ring: durable buffer in front of or behind another cog (see `--help`).
//!
//!   cog-ring --mode intake --listen HOST:PORT --out fleet.raw/ring-in --schema senml.v1
//!   cog-ring --mode output --in fleet.state/gw --out fleet.durable --schema senml.v1
//!   cog-ring --once
//!
//! Intake binds nothing unless `--listen` is given: the placement supplies the endpoint.
//!
//! One process owns a ring directory: it holds an exclusive lock on `ring.lock` there
//! while it runs, and `--once` reads `status.json` and that lock.

use std::fs::{File, OpenOptions};
use std::path::Path;
use std::process::ExitCode;

use cog_ring::config::{Command, Env, help_text, parse_args};
use serde_json::{Value, json};

#[cfg(unix)]
mod bus;
#[cfg(unix)]
mod intake;
#[cfg(unix)]
mod run;

const MANIFEST: &str = include_str!("../cog.toml");

/// Rewrites `status.json` atomically (write a temporary file, then rename).
pub(crate) fn write_status(dir: &str, v: &Value) {
    let tmp = Path::new(dir).join("status.json.tmp");
    if std::fs::write(&tmp, v.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, Path::new(dir).join("status.json"));
    }
}

#[cfg(unix)]
fn try_lock(f: &File) -> bool {
    use std::os::fd::AsRawFd;
    // SAFETY: flock on a descriptor this File owns for the call; no memory is shared.
    unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

fn lock_file(dir: &str) -> std::io::Result<File> {
    std::fs::create_dir_all(dir)?;
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(Path::new(dir).join("ring.lock"))
}

/// One health line for `dir`: running when another process holds the lock. With no
/// directory configured it reports `no_source` and succeeds.
fn once(dir: &str) -> ExitCode {
    if dir.is_empty() {
        println!(
            "{}",
            json!({"status": "no_source", "running": false, "dir": null, "last": null})
        );
        return ExitCode::SUCCESS;
    }
    let running = match lock_file(dir) {
        Ok(f) => !try_lock(&f),
        Err(_) => false,
    };
    let last: Value = std::fs::read(Path::new(dir).join("status.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null);
    let status = if running { "ok" } else { "no_source" };
    println!(
        "{}",
        json!({"status": status, "running": running, "dir": dir, "last": last})
    );
    if running {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let env = Env {
        bus: std::env::var("WEFTOS_COGBUS").ok(),
        data_dir: std::env::var("COGNITUM_COG_DATA_DIR").ok(),
    };
    let cfg = match parse_args(&args, env) {
        Ok(Command::Help) => {
            print!("{}", help_text());
            return ExitCode::SUCCESS;
        }
        Ok(Command::Version) => {
            println!("cog-ring {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Ok(Command::Manifest) => {
            print!("{MANIFEST}");
            return ExitCode::SUCCESS;
        }
        Ok(Command::Once { dir }) => return once(&dir),
        Ok(Command::Run(c)) => *c,
        Err(e) => {
            eprintln!("cog-ring: {e}");
            return ExitCode::from(2);
        }
    };
    let lock = match lock_file(&cfg.dir) {
        Ok(f) if try_lock(&f) => f,
        Ok(_) => {
            eprintln!("cog-ring: {} is in use by another ring process", cfg.dir);
            return ExitCode::from(1);
        }
        Err(e) => {
            eprintln!("cog-ring: lock {}: {e}", cfg.dir);
            return ExitCode::from(1);
        }
    };
    let mut runner = match run::Runner::open(cfg) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("cog-ring: {e}");
            return ExitCode::from(1);
        }
    };
    let why = runner.run();
    drop(lock);
    eprintln!("cog-ring: {why}");
    ExitCode::from(1)
}
