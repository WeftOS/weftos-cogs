//! The launcher's command line. A refusal is behaviour: it exits 2 with a reason and opens no
//! window.

use std::process::Command;

fn run(args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_weft-t8l-scope"))
        .args(args)
        .output()
        .expect("the binary runs");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn help_prints_usage_and_exits_zero() {
    let (code, out, _) = run(&["--help"]);
    assert_eq!(code, Some(0));
    for needle in ["--simulate", "--device", "--cogs-dir", "--profiles-dir"] {
        assert!(out.contains(needle), "{needle} missing from:\n{out}");
    }
}

#[test]
fn unknown_and_conflicting_arguments_are_refused_with_exit_2() {
    for args in [
        &["--exec", "sh"][..],
        &["--cogs-dir"],
        &["--simulate", "--device", "COM3"],
        &["stray"],
    ] {
        let (code, out, err) = run(args);
        assert_eq!(code, Some(2), "{args:?}: stdout {out:?} stderr {err:?}");
        assert!(err.starts_with("weft-t8l-scope:"), "{args:?}: {err:?}");
        assert!(out.is_empty(), "{args:?}: nothing on stdout, got {out:?}");
    }
}
