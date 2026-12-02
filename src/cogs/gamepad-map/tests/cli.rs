//! Binary-level checks: --help, argument refusal, --simulate, and the stdin to stdout
//! pipeline with malformed input, profile messages and persisted profiles.

use std::io::Write;
use std::process::{Command, Output, Stdio};

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_cog-gamepad-map"))
}

fn scratch(label: &str) -> std::path::PathBuf {
    let p = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn run_with_stdin(args: &[&str], input: &str) -> Output {
    let mut child = bin()
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn stdout_lines(out: &Output) -> Vec<serde_json::Value> {
    String::from_utf8(out.stdout.clone())
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{l}: {e}")))
        .collect()
}

fn summary(out: &Output) -> serde_json::Value {
    let err = String::from_utf8_lossy(&out.stderr);
    let line = err
        .lines()
        .rev()
        .find(|l| l.contains("\"event\":\"summary\""))
        .unwrap_or_else(|| panic!("no summary in {err}"));
    serde_json::from_str::<serde_json::Value>(line).unwrap()["stats"].clone()
}

const FRAME: &str = r#"{"axes":[0.5,-0.5,0.0,1.0,-1.0,1.0],"buttons":[true,false,false,true,false,false,false,false,false,false],"hats":[[0,1]],"t_ns":77,"provenance":{"kind":"test"}}"#;

#[test]
fn help_exits_zero_and_lists_console_commands() {
    let out = bin().arg("--help").output().unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("--once --simulate"));
}

#[test]
fn unknown_argument_and_bad_values_are_refused() {
    for args in [
        &["--exec", "sh"][..],
        &["--rate-hz", "0"],
        &["--frames", "x"],
        &["--name", "A B"],
    ] {
        let out = bin().args(args).stdin(Stdio::null()).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
}

#[test]
fn once_simulate_prints_one_marked_mapped_line() {
    let out = bin()
        .args(["--once", "--simulate"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let lines = stdout_lines(&out);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["schema"], "gamepad.mapped.v1");
    assert_eq!(lines[0]["profile"], "default");
    assert_eq!(lines[0]["provenance"]["simulated"], true);
}

#[test]
fn simulate_frames_runs_n_lines_through_the_same_mapper() {
    let out = bin()
        .args(["--simulate", "--frames", "5", "--rate-hz", "1000"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(out.status.success());
    let lines = stdout_lines(&out);
    assert_eq!(lines.len(), 5);
    let t: Vec<u64> = lines.iter().map(|l| l["t_ns"].as_u64().unwrap()).collect();
    assert!(t.windows(2).all(|w| w[0] < w[1]), "{t:?}");
}

#[test]
fn pipeline_maps_frames_and_survives_malformed_lines() {
    let dir = scratch("pipeline");
    let input = format!(
        "{{broken\n\n{FRAME}\nnot json at all\n[1]\n{FRAME}\n{{\"axes\":[0.0],\"t_ns\":1}}\n"
    );
    let out = run_with_stdin(&["--profiles-dir", dir.to_str().unwrap()], &input);
    assert!(out.status.success(), "{out:?}");
    let lines = stdout_lines(&out);
    assert_eq!(lines.len(), 2, "{lines:?}");
    let m = &lines[0];
    assert_eq!(m["lx"], 0.5);
    assert_eq!(m["ly"], -0.5);
    assert_eq!(m["ry"], 1.0);
    assert_eq!(m["lt"], 0.0);
    assert_eq!(m["rt"], 1.0);
    // A (0x1000) + Y (0x8000, button 3) + DPAD_UP (0x0001)
    assert_eq!(m["buttons"], 0x1000 | 0x8000 | 0x0001);
    assert_eq!(m["t_ns"], 77);
    assert_eq!(m["provenance"]["kind"], "test");
    let s = summary(&out);
    assert_eq!(s["mapped"], 2);
    assert_eq!(s["malformed"], 3);
    assert_eq!(s["unmappable"], 1);
}

#[test]
fn replaced_profile_is_persisted_and_a_new_process_can_start_on_it() {
    let dir = scratch("persist");
    let d = dir.to_str().unwrap();
    let replace = r#"{"schema":"gamepad.profile.v1","op":"replace","name":"inv","profile":{"axes":{"lx":{"source":0,"invert":true}}}}"#;
    let out = run_with_stdin(&["--profiles-dir", d], &format!("{replace}\n{FRAME}\n"));
    assert!(out.status.success(), "{out:?}");
    let lines = stdout_lines(&out);
    assert_eq!(
        (lines[0]["lx"].as_f64(), lines[0]["profile"].as_str()),
        (Some(-0.5), Some("inv"))
    );
    assert!(dir.join("inv.toml").is_file());

    let out = run_with_stdin(
        &["--profiles-dir", d, "--profile", "inv"],
        &format!("{FRAME}\n"),
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(stdout_lines(&out)[0]["lx"], -0.5);
}

#[test]
fn bad_profile_names_never_touch_the_file_system() {
    let dir = scratch("names");
    let d = dir.to_str().unwrap();
    let evil = r#"{"schema":"gamepad.profile.v1","op":"replace","name":"../escape","profile":{}}"#;
    let out = run_with_stdin(&["--profiles-dir", d], &format!("{evil}\n"));
    assert!(out.status.success());
    assert_eq!(summary(&out)["profile_errors"], 1);
    assert!(!dir.parent().unwrap().join("escape.toml").exists());
    assert!(std::fs::read_dir(&dir).unwrap().next().is_none());
}

#[test]
fn missing_start_profile_is_refused_with_exit_2() {
    let dir = scratch("nostart");
    let out = run_with_stdin(
        &[
            "--profiles-dir",
            dir.to_str().unwrap(),
            "--profile",
            "absent",
        ],
        "",
    );
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
}

#[test]
fn oversized_line_is_counted_and_the_next_frame_still_maps() {
    let dir = scratch("big");
    let input = format!("{}\n{FRAME}\n", "x".repeat(200_000));
    let out = run_with_stdin(&["--profiles-dir", dir.to_str().unwrap()], &input);
    assert_eq!(stdout_lines(&out).len(), 1);
    assert_eq!(summary(&out)["oversized"], 1);
}

#[test]
fn once_stops_after_the_first_mapped_frame() {
    let dir = scratch("once");
    let out = run_with_stdin(
        &["--once", "--profiles-dir", dir.to_str().unwrap()],
        &format!("{FRAME}\n{FRAME}\n"),
    );
    assert_eq!(stdout_lines(&out).len(), 1);
}
