//! The scope's child-process transport against the real cog binaries.
//!
//! Needs `cog-t8l-link`, `cog-gamepad-map` and `cog-virtual-pad-out` built, which a plain
//! `cargo test -p cog-t8l-scope` does not do (the cogs are standalone crates outside the
//! workspace). `scripts/t8l-chain-e2e.sh` builds them and runs this test with
//! `COG_T8L_SCOPE_COGS_DIR` set; run alone it is ignored, and when forced without that
//! variable it fails rather than passing on nothing.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use cog_gamepad_map::profile::Profile;
use cog_t8l_scope::chain::{
    Chain, ChainConfig, ChainEvent, ChildKind, ChildStatus, FrameSource, LinkSource, VirtualOut,
};
use cog_t8l_scope::process::ProcessChain;

const NEEDS_COGS: &str =
    "needs the built cog binaries: set COG_T8L_SCOPE_COGS_DIR (scripts/t8l-chain-e2e.sh does)";

fn cogs_dir() -> PathBuf {
    PathBuf::from(
        std::env::var("COG_T8L_SCOPE_COGS_DIR")
            .expect("COG_T8L_SCOPE_COGS_DIR must name the directory holding the cog binaries"),
    )
}

fn profile() -> Profile {
    let text = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/e2e-t8l.toml"),
    )
    .expect("the fixture is in the repository");
    Profile::from_toml(&text).expect("the fixture is a valid profile")
}

fn count(evs: &[ChainEvent], pred: impl Fn(&ChainEvent) -> bool) -> usize {
    evs.iter().filter(|e| pred(e)).count()
}

fn collect_until(
    chain: &mut ProcessChain,
    limit: Duration,
    done: impl Fn(&[ChainEvent]) -> bool,
) -> Vec<ChainEvent> {
    let end = Instant::now() + limit;
    let mut evs = Vec::new();
    while Instant::now() < end {
        evs.extend(chain.poll());
        if done(&evs) {
            return evs;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    evs
}

#[test]
#[ignore = "needs the built cog binaries: set COG_T8L_SCOPE_COGS_DIR (scripts/t8l-chain-e2e.sh does)"]
fn the_simulated_chain_runs_as_child_processes_and_maps_frames() {
    let mut chain = ProcessChain::new(cogs_dir());
    chain
        .start(&ChainConfig {
            link: Some(LinkSource::Simulate),
            frames: FrameSource::T8lChannels,
            virtual_out: VirtualOut::DryRun,
        })
        .unwrap_or_else(|e| panic!("{NEEDS_COGS}: {e}"));
    chain
        .send_profile("e2e-t8l", &profile())
        .expect("queued for the mapper");
    let evs = collect_until(&mut chain, Duration::from_secs(8), |e| {
        count(
            e,
            |x| matches!(x, ChainEvent::Mapped(m) if m["profile"] == "e2e-t8l"),
        ) >= 20
            && count(e, |x| matches!(x, ChainEvent::PadReport(_))) >= 20
            && count(
                e,
                |x| matches!(x, ChainEvent::State(s) if s["device_info"]["device_name"].is_string()),
            ) >= 1
    });
    let mapped = evs
        .iter()
        .filter(|e| matches!(e, ChainEvent::Mapped(m) if m["profile"] == "e2e-t8l"))
        .count();
    let reports = evs
        .iter()
        .filter(|e| matches!(e, ChainEvent::PadReport(_)))
        .count();
    assert!(
        mapped >= 20,
        "mapped frames under the test profile: {mapped}"
    );
    assert!(
        reports >= 20,
        "reports out of the far end of the chain: {reports}"
    );
    assert!(
        evs.iter()
            .any(|e| matches!(e, ChainEvent::State(s) if s["simulated"] == true)),
        "the radio state says it is simulated"
    );

    // A command goes to t8l-link and its answer comes back, the refusal included.
    chain
        .send_command(&serde_json::json!({"id": "e2e-bind", "cmd": "bind"}))
        .expect("queued");
    let evs = collect_until(&mut chain, Duration::from_secs(5), |e| {
        e.iter()
            .any(|x| matches!(x, ChainEvent::Event(v) if v["id"] == "e2e-bind"))
    });
    let bind = evs
        .iter()
        .find_map(|e| match e {
            ChainEvent::Event(v) if v["id"] == "e2e-bind" => Some(v.clone()),
            _ => None,
        })
        .expect("t8l-link answered the bind command");
    assert_eq!(
        (bind["status"].as_str(), bind["reason"].as_str()),
        (Some("error"), Some("refused")),
        "{bind}"
    );

    chain.stop();
    assert!(!chain.is_running());
}

#[test]
#[ignore = "needs the built cog binaries: set COG_T8L_SCOPE_COGS_DIR (scripts/t8l-chain-e2e.sh does)"]
fn a_child_that_dies_is_a_status_not_a_crash() {
    let mut chain = ProcessChain::new(cogs_dir());
    // A port that does not exist: t8l-link keeps retrying, so use a malformed one it refuses
    // at start-up (exit code 2) to make the child end.
    chain
        .start(&ChainConfig {
            link: Some(LinkSource::Port("/not/a/serial/device".into())),
            frames: FrameSource::T8lChannels,
            virtual_out: VirtualOut::Off,
        })
        .unwrap_or_else(|e| panic!("{NEEDS_COGS}: {e}"));
    let evs = collect_until(&mut chain, Duration::from_secs(5), |e| {
        e.iter().any(|x| {
            matches!(
                x,
                ChainEvent::Child {
                    kind: ChildKind::T8lLink,
                    status: ChildStatus::Exited(_)
                }
            )
        })
    });
    let died = evs.iter().find_map(|e| match e {
        ChainEvent::Child {
            kind: ChildKind::T8lLink,
            status: ChildStatus::Exited(code),
        } => Some(*code),
        _ => None,
    });
    assert_eq!(
        died,
        Some(Some(2)),
        "t8l-link refuses the path and exits 2; the scope reports it"
    );
    assert!(
        evs.iter().any(|e| matches!(e, ChainEvent::Log { kind: ChildKind::T8lLink, line } if line.contains("--device"))),
        "the child's reason is in the log"
    );
    // The scope is still up and can stop cleanly.
    chain.stop();
}

#[test]
fn without_the_cog_binaries_start_refuses_and_names_what_is_missing() {
    let dir = std::env::temp_dir().join("cog-t8l-scope-empty-cogs-dir");
    let mut chain = ProcessChain::new(dir);
    let err = chain
        .start(&ChainConfig {
            link: Some(LinkSource::Simulate),
            frames: FrameSource::T8lChannels,
            virtual_out: VirtualOut::Off,
        })
        .expect_err("no binaries here");
    assert!(err.to_string().contains("cog-t8l-link"), "{err}");
    assert!(!chain.is_running());
}
