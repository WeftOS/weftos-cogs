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
fn a_profile_with_a_relative_launch_program_is_refused_and_not_stored() {
    let dir = scratch("launch");
    let d = dir.to_str().unwrap();
    let relative = r#"{"schema":"gamepad.profile.v1","op":"replace","name":"rel","profile":{"launch":{"program":"sim.exe"}}}"#;
    let out = run_with_stdin(&["--profiles-dir", d], &format!("{relative}\n"));
    assert!(out.status.success());
    assert_eq!(summary(&out)["profile_errors"], 1);
    assert!(!dir.join("rel.toml").exists());
    let absolute = r#"{"schema":"gamepad.profile.v1","op":"replace","name":"abs","profile":{"launch":{"program":"/usr/bin/sim"}}}"#;
    let out = run_with_stdin(&["--profiles-dir", d], &format!("{absolute}\n"));
    assert_eq!(summary(&out)["profile_errors"], 0);
    assert!(dir.join("abs.toml").is_file());
}

#[cfg(unix)]
#[test]
fn a_relative_bus_path_is_refused_with_exit_2() {
    let out = bin()
        .args(["--bus", "relative.sock"])
        .env_remove("WEFTOS_COGBUS")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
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

/// What gamepad-in really prints: a no-device report with every value null, then a live
/// frame with one NaN axis (null) and the platform code of every element.
#[test]
fn gamepad_in_null_frames_do_not_silence_the_chain() {
    let dir = scratch("nulls");
    let replace = r#"{"schema":"gamepad.profile.v1","op":"replace","name":"by-code","profile":{"axes":{"lx":{"code":0},"ly":{"code":1},"rx":{"code":3}},"buttons":[{"target":"A","button_code":289},{"target":"B","axis_code":5,"threshold":0.5,"when":"above"}]}}"#;
    let no_device = r#"{"schema":"gamepad.frame.v1","provenance":"live","health":"no_device","seq":1,"t_ns":1,"device":null,"axes":null,"axis_codes":null,"buttons":null,"button_codes":null,"hats":null,"hint":"plug one in"}"#;
    let live = r#"{"schema":"gamepad.frame.v1","provenance":"live","health":"ok","seq":2,"t_ns":2,"device":{"id":3,"name":"Pad","uuid":"00"},"axes":[null,0.5,-0.25,0.9],"axis_codes":[0,1,3,5],"buttons":[false,true],"button_codes":[288,289],"hats":[]}"#;
    let out = run_with_stdin(
        &["--profiles-dir", dir.to_str().unwrap()],
        &format!("{replace}\n{no_device}\n{live}\n"),
    );
    assert!(out.status.success(), "{out:?}");
    let lines = stdout_lines(&out);
    assert_eq!(lines.len(), 1, "only the live frame maps: {lines:?}");
    let by_code = &lines[0];
    assert_eq!(by_code["lx"], 0.0, "the null axis reads neutral");
    assert_eq!(by_code["ly"], 0.5);
    assert_eq!(by_code["rx"], -0.25, "axis code 3 sits at position 2");
    assert_eq!(
        by_code["buttons"],
        0x1000 | 0x2000,
        "A from button 289, B from axis 5"
    );
    let s = summary(&out);
    assert_eq!(s["no_reading"], 1);
    assert_eq!(s["malformed"], 0);
}

/// `cog-t8l-link --channels | cog-gamepad-map`: the radio cog prints its own state and event
/// envelopes on the same stdout as its frame envelopes (ten axes by code, no buttons, no
/// hats). Frames map, the other envelopes are skipped and counted apart from garbage.
#[test]
fn t8l_link_channel_stream_maps_and_its_other_envelopes_are_skipped() {
    let dir = scratch("t8l-stream");
    let state = r#"{"topic":"radio.t8l.state","schema":"t8l.state.v1","source":"t8l0","t_ms":5,"body":{"connected":true,"simulated":true,"device_info":{"device_name":"RadioMaster T8L"}}}"#;
    let event = r#"{"topic":"radio.t8l.event","schema":"t8l.event.v1","source":"t8l0","t_ms":6,"body":{"cmd":"startup","status":"ok","simulated":true}}"#;
    let frame = |seq: u64, axes: &str| {
        format!(
            r#"{{"topic":"input.gamepad.frame","schema":"gamepad.frame.v1","source":"t8l0","t_ms":7,"body":{{"schema":"gamepad.frame.v1","provenance":"simulated","health":"ok","seq":{seq},"t_ns":{seq},"device":{{"id":"t8l","name":"RadioMaster T8L","uuid":"t8l"}},"axes":{axes},"axis_codes":[0,1,2,3,4,5,6,7,8,9],"buttons":[],"button_codes":[],"hats":[]}}}}"#
        )
    };
    let no_device = r#"{"topic":"input.gamepad.frame","schema":"gamepad.frame.v1","source":"t8l0","t_ms":8,"body":{"schema":"gamepad.frame.v1","provenance":"live","health":"no_source","seq":9,"t_ns":9,"device":null,"axes":null,"axis_codes":null,"buttons":null,"button_codes":null,"hats":null,"hint":"serial link down"}}"#;
    // aileron 0, elevator 1, throttle 2, rudder 3; channel 5 is null (not a plausible reading).
    let profile = r#"{"schema":"gamepad.profile.v1","op":"replace","name":"radio","persist":false,"profile":{"axes":{"rx":{"code":0},"ry":{"code":1},"lt":{"code":2},"lx":{"code":3},"rt":{"code":5}}}}"#;
    let input = [
        profile.to_string(),
        state.to_string(),
        frame(1, "[0.5,-0.5,1.0,0.25,0.0,null,0.0,0.0,0.0,0.0]"),
        event.to_string(),
        "garbage".to_string(),
        no_device.to_string(),
        frame(2, "[-1.0,0.0,0.0,0.0,0.0,0.0,0.0,0.0,0.0,0.0]"),
        state.to_string(),
    ]
    .join("\n");
    let out = run_with_stdin(
        &["--profiles-dir", dir.to_str().unwrap()],
        &format!("{input}\n"),
    );
    assert!(out.status.success(), "{out:?}");
    let lines = stdout_lines(&out);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines[0]["rx"], 0.5);
    assert_eq!(lines[0]["ry"], -0.5);
    assert_eq!(lines[0]["lt"], 1.0);
    assert_eq!(lines[0]["lx"], 0.25);
    assert_eq!(lines[0]["rt"], 0.0, "the null channel reads neutral");
    assert_eq!(
        lines[0]["buttons"], 0,
        "a frame with no buttons presses none"
    );
    assert_eq!(lines[1]["rx"], -1.0);
    let s = summary(&out);
    assert_eq!(s["mapped"], 2);
    assert_eq!(s["foreign"], 3, "two state lines and one event line");
    assert_eq!(s["malformed"], 1, "only the garbage line");
    assert_eq!(s["no_reading"], 1);
    assert_eq!(s["unmappable"], 0);
}

/// The standard profile reads button and hat positions a radio frame does not have: the frame
/// is refused and counted, never padded.
#[test]
fn a_radio_frame_with_no_buttons_or_hats_parses_and_the_standard_profile_refuses_it() {
    let frame = r#"{"schema":"gamepad.frame.v1","health":"ok","t_ns":1,"axes":[0,0,0,0,0,0,0,0,0,0],"axis_codes":[0,1,2,3,4,5,6,7,8,9],"buttons":[],"button_codes":[],"hats":[]}"#;
    let dir = scratch("radio-standard");
    let out = run_with_stdin(
        &["--profiles-dir", dir.to_str().unwrap()],
        &format!("{frame}\n"),
    );
    assert!(out.status.success());
    assert!(stdout_lines(&out).is_empty());
    let s = summary(&out);
    assert_eq!(
        (s["unmappable"].as_u64(), s["malformed"].as_u64()),
        (Some(1), Some(0))
    );
}
