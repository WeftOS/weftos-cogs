//! Binary-level checks that need no radio: --help, argument refusal, the fail-honest line for a
//! device that does not exist, and the --simulate path end to end through stdin and stdout.

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_cog-t8l-link"))
}

fn lines(out: &[u8]) -> Vec<Value> {
    String::from_utf8(out.to_vec())
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("not JSON ({e}): {l}")))
        .collect()
}

fn of_topic<'a>(v: &'a [Value], topic: &str) -> Vec<&'a Value> {
    v.iter().filter(|l| l["topic"] == topic).collect()
}

/// Run `bin args` with `stdin_text` on stdin (then EOF) and return stdout lines.
fn run_with_stdin(args: &[&str], stdin_text: &str) -> (std::process::ExitStatus, Vec<Value>) {
    let mut child = bin()
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin_text.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (out.status, lines(&out.stdout))
}

#[test]
fn help_exits_zero_and_lists_console_commands() {
    let out = bin().arg("--help").output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("--once --simulate"), "{text}");
}

#[test]
fn guide_prints_the_bundle() {
    let out = bin().arg("--guide").output().unwrap();
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(v["toml"].as_str().unwrap().contains("cog = \"t8l-link\""));
    for page in ["start", "setup", "safety", "troubleshoot", "api"] {
        assert!(
            v["pages"][page].as_str().unwrap().starts_with("# "),
            "{page}"
        );
    }
}

#[test]
fn every_console_command_is_read_only() {
    let toml = include_str!("../cog.toml");
    let line = toml
        .lines()
        .find(|l| l.starts_with("allowed_commands"))
        .expect("allowed_commands");
    let cmds: Vec<&str> = line.split('"').skip(1).step_by(2).collect();
    assert!(cmds.len() >= 2, "{line}");
    for c in cmds {
        // Every console command is --help or a --once read; none can carry a command line.
        assert!(
            c == "--help" || c == "--guide" || c.starts_with("--once "),
            "{c}"
        );
        assert!(
            !c.contains("write") && !c.contains("bind") && !c.contains("calibrate"),
            "{c}"
        );
    }
}

#[test]
fn unknown_argument_is_refused_with_no_output() {
    let out = bin()
        .args(["--once", "--simulate", "--exec", "sh"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
}

#[test]
fn device_outside_dev_and_shell_text_are_refused() {
    for bad in ["/etc/hosts", "/dev/../etc/hosts", "/dev/x; reboot", "COM3"] {
        let out = bin().args(["--once", "--device", bad]).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{bad}");
        assert!(out.stdout.is_empty(), "{bad}");
    }
}

#[test]
fn no_device_and_no_simulate_is_refused() {
    let out = bin().arg("--once").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn a_missing_device_reports_not_connected_and_exits_zero() {
    let t0 = Instant::now();
    let out = bin()
        .args(["--once", "--device", "/dev/t8l-link-test-does-not-exist"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(t0.elapsed() < Duration::from_secs(15));
    assert!(out.status.success());
    let v = lines(&out.stdout);
    let states = of_topic(&v, "radio.t8l.state");
    assert_eq!(states.len(), 1, "{v:?}");
    let b = &states[0]["body"];
    assert_eq!(b["connected"], false);
    assert!(b["error"]
        .as_str()
        .unwrap()
        .contains("t8l-link-test-does-not-exist"));
    assert!(b["device_info"].is_null());
    assert_eq!(b["simulated"], false);
}

#[test]
fn simulate_once_reads_version_and_settings_and_marks_them_simulated() {
    let (status, v) = run_with_stdin(&["--once", "--simulate"], "");
    assert!(status.success());
    let ev = of_topic(&v, "radio.t8l.event");
    assert_eq!(ev.len(), 1, "{v:?}");
    assert_eq!(ev[0]["schema"], "t8l.event.v1");
    assert_eq!(ev[0]["body"]["cmd"], "startup");
    assert_eq!(ev[0]["body"]["status"], "ok");
    assert_eq!(ev[0]["body"]["simulated"], true);
    let last = of_topic(&v, "radio.t8l.state").into_iter().last().unwrap();
    assert_eq!(last["schema"], "t8l.state.v1");
    assert_eq!(last["body"]["simulated"], true);
    assert_eq!(
        last["body"]["device_info"]["device_name"],
        "RadioMaster T8L"
    );
    assert_eq!(last["body"]["channel_map"]["stick_mode"], 2);
}

#[test]
fn stdin_commands_run_and_echo_their_id() {
    // --once exits after the startup read, so run continuously and close stdin after the commands.
    let input = concat!(
        r#"{"id":"c1","cmd":"version"}"#,
        "\n",
        r#"{"topic":"radio.t8l.cmd","schema":"t8l.cmd.v1","body":{"id":"c2","cmd":"write_settings","settings":{"volume":12}}}"#,
        "\n",
        r#"{"id":"c3","cmd":"calibrate","step":"done"}"#,
        "\n",
        r#"{"id":"c4","cmd":"factory_reset"}"#,
        "\n",
        "not json\n",
    );
    let mut child = bin()
        .arg("--simulate")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    std::thread::sleep(Duration::from_millis(2500));
    child.kill().unwrap();
    let v = lines(&child.wait_with_output().unwrap().stdout);
    let ev: Vec<&Value> = of_topic(&v, "radio.t8l.event")
        .into_iter()
        .map(|e| &e["body"])
        .collect();
    let by_id = |id: &str| {
        ev.iter()
            .find(|e| e["id"] == id)
            .copied()
            .unwrap_or_else(|| panic!("no event {id}: {ev:?}"))
    };
    assert_eq!(by_id("c1")["status"], "ok");
    assert_eq!(by_id("c1")["detail"]["firmware_version"], "V1.9");
    assert_eq!(by_id("c2")["status"], "ok");
    assert_eq!(by_id("c2")["detail"]["device_info"]["volume"], 12);
    assert_eq!(
        (
            by_id("c3")["status"].as_str(),
            by_id("c3")["reason"].as_str()
        ),
        (Some("error"), Some("refused"))
    );
    assert_eq!(by_id("c4")["reason"], "unknown_command");
    assert!(
        ev.iter()
            .any(|e| e["id"].is_null() && e["reason"] == "bad_command"),
        "{ev:?}"
    );
    assert!(ev.iter().all(|e| e["simulated"] == true));
}

#[test]
fn closing_stdin_does_not_stop_the_cog() {
    let mut child = bin()
        .arg("--simulate")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(
        child.try_wait().unwrap().is_none(),
        "exited after stdin closed"
    );
    child.kill().unwrap();
    let v = lines(&child.wait_with_output().unwrap().stdout);
    assert!(!of_topic(&v, "radio.t8l.state").is_empty());
}
