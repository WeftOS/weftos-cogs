//! Binary-level checks that need no controller: --help, argument refusal, the simulated
//! path end to end, and the honest null report when nothing is connected.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_cog-gamepad-in"))
}

fn one_line(out: &std::process::Output) -> serde_json::Value {
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8(out.stdout.clone()).unwrap();
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 1, "{stdout}");
    serde_json::from_str(lines[0]).unwrap()
}

#[test]
fn help_exits_zero_and_lists_console_commands() {
    let out = bin().arg("--help").output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("--once --simulate"), "{text}");
}

#[test]
fn unknown_and_malformed_arguments_are_refused_with_exit_2_and_empty_stdout() {
    for args in [
        &["--once", "--exec", "sh"][..],
        &["--rate", "0"],
        &["--rate", "fast"],
        &["--rate", "9"],
        &["--device"],
        &["--source", "a/b"],
    ] {
        let out = bin().args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}");
        assert!(!out.stderr.is_empty(), "{args:?}");
    }
}

#[cfg(unix)]
#[test]
fn a_relative_bus_path_is_refused_with_exit_2() {
    let out = bin()
        .args(["--once", "--simulate", "--bus", "relative.sock"])
        .env_remove("WEFTOS_COGBUS")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
}

#[test]
fn simulate_once_prints_one_simulated_frame_in_the_contract_shape() {
    let v = one_line(&bin().args(["--once", "--simulate"]).output().unwrap());
    assert_eq!(v["schema"], "gamepad.frame.v1");
    assert_eq!(v["provenance"], "simulated");
    assert_eq!(v["health"], "ok");
    assert!(v["device"]["name"].is_string());
    assert!(v["device"]["uuid"].is_string());
    assert!(v["device"]["id"].is_u64());
    for a in v["axes"].as_array().unwrap() {
        let x = a.as_f64().unwrap();
        assert!((-1.0..=1.0).contains(&x), "{x}");
    }
    assert!(v["buttons"]
        .as_array()
        .unwrap()
        .iter()
        .all(|b| b.is_boolean()));
    for h in v["hats"].as_array().unwrap() {
        for c in h.as_array().unwrap() {
            assert!([-1, 0, 1].contains(&c.as_i64().unwrap()));
        }
    }
    assert_eq!(
        v["axes"].as_array().unwrap().len(),
        v["axis_codes"].as_array().unwrap().len()
    );
    assert!(v["t_ns"].as_u64().unwrap() > 1_000_000_000_000_000_000);
}

#[test]
fn simulate_list_names_the_simulated_device() {
    let v = one_line(&bin().args(["--list", "--simulate"]).output().unwrap());
    assert_eq!(v["schema"], "gamepad.list.v1");
    assert_eq!(v["provenance"], "simulated");
    assert_eq!(v["count"], 1);
    assert_eq!(v["devices"][0]["name"], "Simulated Gamepad");
}

#[test]
fn device_filter_selects_by_name_and_a_miss_is_a_null_report() {
    let hit = one_line(
        &bin()
            .args(["--once", "--simulate", "--device", "SIMULATED"])
            .output()
            .unwrap(),
    );
    assert_eq!(hit["health"], "ok");
    let miss = one_line(
        &bin()
            .args(["--once", "--simulate", "--device", "flight stick"])
            .output()
            .unwrap(),
    );
    assert_eq!(miss["health"], "no_device");
    for k in [
        "device",
        "axes",
        "axis_codes",
        "buttons",
        "button_codes",
        "hats",
    ] {
        assert!(miss[k].is_null(), "{k}");
    }
    assert!(miss["hint"].as_str().unwrap().contains("flight stick"));
}

#[test]
fn live_once_without_a_controller_is_an_honest_null_report_and_exits_zero() {
    // A test host has no controller. Whether the input layer opens (no_device) or not
    // (no_source) depends on the host; either way nothing may be made up.
    let v = one_line(&bin().arg("--once").output().unwrap());
    assert_eq!(v["provenance"], "live");
    let health = v["health"].as_str().unwrap();
    if health != "ok" {
        assert!(health == "no_device" || health == "no_source", "{health}");
        assert!(v["axes"].is_null() && v["buttons"].is_null() && v["hats"].is_null());
        assert!(v["hint"].is_string());
    }
}

#[test]
fn continuous_simulate_streams_lines_and_stops_when_stdout_closes() {
    let mut child = bin()
        .args(["--simulate", "--rate", "250"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut r = BufReader::new(child.stdout.take().unwrap());
    let mut seqs = vec![];
    for _ in 0..3 {
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["provenance"], "simulated");
        seqs.push(v["seq"].as_u64().unwrap());
    }
    assert!(seqs.windows(2).all(|w| w[0] < w[1]), "{seqs:?}");
    drop(r);
    let status = child.wait().unwrap();
    assert!(
        status.success(),
        "a closed stdout is a clean stop: {status:?}"
    );
}
