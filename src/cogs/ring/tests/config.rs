//! The command line.

use std::time::Duration;

use cog_ring::config::{Command, Config, Env, Mode, parse_args};
use cog_ring_core::WhenFull;

fn args(a: &str) -> Vec<String> {
    a.split_whitespace().map(str::to_owned).collect()
}

fn run(a: &str) -> Config {
    match parse_args(&args(a), Env::default()) {
        Ok(Command::Run(c)) => *c,
        other => panic!("{a}: {other:?}"),
    }
}

fn err(a: &str) -> String {
    match parse_args(&args(a), Env::default()) {
        Err(e) => e,
        other => panic!("{a} should fail: {other:?}"),
    }
}

#[test]
fn the_three_modes_parse() {
    let c = run(
        "--mode intake --listen 127.0.0.1:7100 --out fleet.raw/ring-in --schema senml.v1 --dir /d",
    );
    assert_eq!(
        c.mode,
        Mode::Intake {
            listen: "127.0.0.1:7100".into()
        }
    );
    assert_eq!(c.out_source.as_deref(), Some("ring-in"));
    assert_eq!(c.when_full, WhenFull::Backpressure);

    let c = run(
        "--mode output --in fleet.state/gw --out fleet.durable --schema senml.v1 --dir /d \
                 --require fleet.x/y --hold-ms 1000 --poll-ms 50",
    );
    assert!(matches!(c.mode, Mode::Output { .. }));
    assert_eq!(c.out_source, None, "keeps each message's source");
    assert_eq!(
        c.when_full,
        WhenFull::DropOldest,
        "output drops oldest by default"
    );
    assert_eq!(c.require.len(), 1);
    assert_eq!(c.hold, Duration::from_millis(1000));

    let c = run("--mode relay --in up.stream/* --out held --schema telemetry.v1 --dir /d");
    assert_eq!(c.mode.name(), "relay");
    assert!(
        err("--mode relay --in up.stream/* --out held --schema telemetry.v1 --dir /d --bogus")
            .contains("unknown argument")
    );
}

#[test]
fn bad_combinations_are_refused() {
    assert!(
        err("--mode relay --in fleet.raw/* --out fleet.raw/x --schema senml.v1 --dir /d")
            .contains("share the kind")
    );
    assert!(
        err("--mode intake --out fleet.raw --schema senml.v1 --dir /d --listen :1")
            .contains("source")
    );
    assert!(err("--mode intake --out fleet.raw/x --schema senml.v1 --dir /d").contains("--listen"));
    assert!(err("--mode relay --out a/b --schema senml.v1 --dir /d").contains("--in"));
    assert!(
        err("--mode intake --listen :1 --out a/b --schema senml.v1 --dir /d --hold-ms 100")
            .contains("4 x")
    );
    assert!(
        err("--mode intake --listen :1 --out a/b*c --schema senml.v1 --dir /d").contains("source")
    );
    assert!(
        err("--mode intake --listen :1 --out a/b --schema senml.v1 --dir /d --slots 1")
            .contains("--slots")
    );
    assert!(err("--mode intake --listen :1 --out a/b --schema senml.v1").contains("--dir"));
}

#[test]
fn empty_optional_values_from_a_manifest_are_unset() {
    let mut a = args("--mode intake --listen 127.0.0.1:1 --out a/b --schema senml.v1 --dir /d");
    a.extend(["--in", "", "--require", "", "--key-field", ""].map(String::from));
    let Ok(Command::Run(c)) = parse_args(&a, Env::default()) else {
        panic!("empty optional values must parse");
    };
    assert!(c.require.is_empty());
    assert_eq!(c.key_field, None);
}

#[test]
fn once_and_the_data_dir_default() {
    let env = Env {
        bus: None,
        data_dir: Some("/var/cog/".into()),
    };
    assert_eq!(
        parse_args(&args("--once"), env.clone()),
        Ok(Command::Once {
            dir: "/var/cog/ring".into()
        })
    );
    // With no directory configured, a bare --once has no ring to look at.
    assert_eq!(
        parse_args(&args("--once"), Env::default()),
        Ok(Command::Once { dir: String::new() })
    );
    let empty = vec!["--once".to_owned(), "--dir".to_owned(), String::new()];
    assert!(
        parse_args(&empty, Env::default()).is_err(),
        "an explicit empty --dir"
    );
    assert_eq!(
        parse_args(&args("--version"), Env::default()),
        Ok(Command::Version)
    );
    assert_eq!(
        parse_args(&args("--manifest"), Env::default()),
        Ok(Command::Manifest)
    );
}

#[test]
fn intake_without_an_endpoint_is_refused_and_an_explicit_one_is_taken_as_given() {
    // No --listen: there is no default bind.
    let e = err("--mode intake --out fleet.raw/x --schema senml.v1 --dir /d");
    assert!(e.contains("no endpoint") && e.contains("placement"), "{e}");
    // An empty --listen is what a host passes for an unset field; it is the same refusal.
    let empty: Vec<String> = "--mode intake --out fleet.raw/x --schema senml.v1 --dir /d --listen"
        .split_whitespace()
        .map(str::to_owned)
        .chain([String::new()])
        .collect();
    let e = parse_args(&empty, Env::default()).expect_err("an empty endpoint");
    assert!(e.contains("no endpoint"), "{e}");
    // An explicit endpoint is used exactly as given, whatever the address.
    for addr in ["127.0.0.1:7100", "10.1.2.3:9000", "[::1]:0"] {
        let c = run(&format!(
            "--mode intake --listen {addr} --out fleet.raw/x --schema senml.v1 --dir /d"
        ));
        assert_eq!(
            c.mode,
            Mode::Intake {
                listen: addr.into()
            }
        );
    }
    // Relay and output never need one.
    run("--mode relay --in fleet.raw/* --out fleet.state/x --schema senml.v1 --dir /d");
}
