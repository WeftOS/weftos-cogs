//! The binary: intake opens no listener unless the placement gives it an endpoint.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const INTAKE: [&str; 6] = [
    "--mode",
    "intake",
    "--out",
    "fleet.raw/ring-in",
    "--schema",
    "senml.v1",
];

fn cog() -> Command {
    Command::new(env!("CARGO_BIN_EXE_cog-ring"))
}

#[test]
fn intake_with_no_endpoint_refuses_to_start_and_touches_nothing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let out = cog()
        .args(INTAKE)
        .arg("--dir")
        .arg(dir.path())
        .output()
        .expect("run");
    assert_eq!(out.status.code(), Some(2), "a usage error, not a crash");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("no endpoint") && err.contains("placement"),
        "{err}"
    );
    assert_eq!(
        std::fs::read_dir(dir.path()).expect("read_dir").count(),
        0,
        "the ring directory is not created before the arguments are accepted"
    );
}

#[test]
fn intake_with_an_explicit_endpoint_listens_and_answers() {
    let dir = tempfile::tempdir().expect("tempdir");
    // Ask the OS for a free port, then hand it to the cog.
    let port = TcpListener::bind("127.0.0.1:0")
        .expect("bind")
        .local_addr()
        .expect("addr")
        .port();
    let addr = format!("127.0.0.1:{port}");
    let mut child = cog()
        .args(INTAKE)
        .args(["--listen", &addr, "--dir"])
        .arg(dir.path())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn");
    let deadline = Instant::now() + Duration::from_secs(10);
    let stream = loop {
        match TcpStream::connect(&addr) {
            Ok(s) => break Some(s),
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => break None,
        }
    };
    let answer = stream.map(|mut s| {
        s.set_read_timeout(Some(Duration::from_secs(10)))
            .expect("timeout");
        s.write_all(b"this is not json\n").expect("write");
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).expect("read");
        line
    });
    child.kill().expect("kill");
    child.wait().expect("wait");
    let answer = answer.expect("the endpoint accepted a connection");
    assert!(answer.starts_with("bad"), "{answer:?}");
}
