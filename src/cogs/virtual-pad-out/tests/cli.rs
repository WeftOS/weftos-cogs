//! Binary-level checks that need no Windows and no driver: usage refusals, the honest
//! no-backend answer, and the dry-run path with its neutralise-on-stall and
//! neutralise-on-end behaviour.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_cog-virtual-pad-out"))
}

fn lines(out: &[u8]) -> Vec<serde_json::Value> {
    String::from_utf8_lossy(out)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{l:?}: {e}")))
        .collect()
}

const HELD: &str =
    r#"{"lx":1.0,"ly":-1.0,"rx":0,"ry":0,"lt":1.0,"rt":0,"buttons":4096,"profile":"t","t_ns":1}"#;

fn events<'a>(v: &'a [serde_json::Value], name: &str) -> Vec<&'a serde_json::Value> {
    v.iter().filter(|e| e["event"] == name).collect()
}

#[test]
fn help_exits_zero() {
    let out = bin().arg("--help").output().unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("--dry-run"));
}

#[test]
fn unknown_and_invalid_arguments_are_refused() {
    for args in [
        &["--exec", "sh"][..],
        &["--timeout-ms", "1"],
        &["--dry-run", "--probe"],
        &["--bus", "rel"],
        &["--source", "*"],
        &["--source", "a/b"],
    ] {
        let out = bin().args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
}

#[cfg(not(windows))]
#[test]
fn probe_reports_no_backend_and_exits_zero() {
    let out = bin().arg("--probe").output().unwrap();
    assert!(out.status.success());
    let v = lines(&out.stdout);
    assert_eq!(v.len(), 1);
    assert_eq!(v[0]["available"], false);
    assert_eq!(v[0]["error"], "no_backend");
}

#[cfg(not(windows))]
#[test]
fn run_without_a_backend_refuses_with_exit_3_and_consumes_nothing() {
    let out = bin()
        .env_remove("WEFTOS_COGBUS")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    let v = lines(&out.stdout);
    assert_eq!(v.len(), 1);
    assert_eq!(v[0]["error"], "no_backend");
}

#[test]
fn guide_bundle_is_printed() {
    let out = bin().arg("--guide").output().unwrap();
    assert!(out.status.success());
    let v = lines(&out.stdout);
    assert!(v[0]["pages"]["setup"].as_str().unwrap().contains("joy.cpl"));
}

#[test]
fn dry_run_converts_frames_and_neutralises_at_end_of_input() {
    let mut child = bin()
        .arg("--dry-run")
        .env_remove("WEFTOS_COGBUS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, "{HELD}").unwrap();
    writeln!(stdin, "not json").unwrap();
    writeln!(stdin, r#"{{"lx":0}}"#).unwrap();
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let v = lines(&out.stdout);
    let reports = events(&v, "report");
    // The held frame, then the neutral report sent when stdin ended.
    assert_eq!(reports.len(), 2, "{v:?}");
    assert_eq!(reports[0]["report"]["lx"], 32767);
    assert_eq!(reports[0]["report"]["ly"], -32767);
    assert_eq!(reports[0]["report"]["lt"], 255);
    assert_eq!(reports[0]["report"]["buttons"], 4096);
    for k in ["lx", "ly", "rx", "ry", "lt", "rt", "buttons"] {
        assert_eq!(reports[1]["report"][k], 0, "{k}");
    }
    let n = events(&v, "neutralised");
    assert_eq!(n.len(), 1);
    assert_eq!(n[0]["reason"], "input_ended");
    let ended = events(&v, "ended");
    assert_eq!(ended[0]["frames"], 1);
    assert_eq!(ended[0]["refused"], 2);
}

#[test]
fn dry_run_neutralises_a_stalled_pipe_while_stdin_stays_open() {
    let mut child = bin()
        .args(["--dry-run", "--timeout-ms", "60"])
        .env_remove("WEFTOS_COGBUS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, "{HELD}").unwrap();
    stdin.flush().unwrap();
    // Keep the pipe open and silent well past the timeout, then close it.
    std::thread::sleep(Duration::from_millis(600));
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    let v = lines(&out.stdout);
    let n = events(&v, "neutralised");
    assert_eq!(n.len(), 1, "{v:?}");
    assert_eq!(
        n[0]["reason"], "stale",
        "the stall, not the end of input, released the pad"
    );
}

/// The whole binary, with garbage arriving every millisecond (far faster than the loop's
/// tick) while a button is held: the pad must be released while the garbage is still
/// flowing, not only once it stops.
#[test]
fn dry_run_releases_a_held_button_while_garbage_keeps_arriving() {
    let mut child = bin()
        .args(["--dry-run", "--timeout-ms", "100"])
        .env_remove("WEFTOS_COGBUS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut seen: Vec<(Instant, serde_json::Value)> = Vec::new();
        for line in BufReader::new(stdout).lines() {
            let line = line.unwrap();
            seen.push((Instant::now(), serde_json::from_str(&line).unwrap()));
        }
        seen
    });
    writeln!(stdin, "{HELD}").unwrap();
    stdin.flush().unwrap();
    let garbage_until = Instant::now() + Duration::from_millis(900);
    while Instant::now() < garbage_until {
        writeln!(stdin, "garbage").unwrap();
        stdin.flush().unwrap();
        std::thread::sleep(Duration::from_millis(1));
    }
    drop(stdin);
    child.wait().unwrap();
    let seen = reader.join().unwrap();
    let stale = seen
        .iter()
        .find(|(_, e)| e["event"] == "neutralised" && e["reason"] == "stale")
        .unwrap_or_else(|| panic!("no stale release at all: {seen:?}"));
    assert!(
        stale.0 < garbage_until - Duration::from_millis(300),
        "released only after the garbage stopped"
    );
}
