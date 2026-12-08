use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::thread;

/// Serves a single static 200 response per connection on an ephemeral port so
/// the CLI can be exercised end to end without a real network target.
fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind an ephemeral port");
    let addr = listener.local_addr().expect("read the bound address");
    thread::spawn(move || {
        for connection in listener.incoming() {
            let Ok(mut stream) = connection else { break };
            let mut buffer = [0u8; 2048];
            let _ = stream.read(&mut buffer);
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
        }
    });
    format!("http://{addr}/")
}

fn lat(args: &[&str]) -> i32 {
    Command::new(env!("CARGO_BIN_EXE_lat"))
        .args(args)
        .output()
        .expect("run the lat binary")
        .status
        .code()
        .expect("the process exited with a code")
}

#[test]
fn exits_zero_on_a_successful_run() {
    let target = serve();
    let code = lat(&[
        &target,
        "-c",
        "1",
        "-d",
        "1s",
        "--no-tui",
        "--unlimited",
        "--acknowledge-risk",
    ]);
    assert_eq!(code, 0);
}

#[test]
fn exits_two_on_a_threshold_breach() {
    let target = serve();
    let code = lat(&[
        &target,
        "-c",
        "1",
        "-d",
        "1s",
        "--no-tui",
        "--unlimited",
        "--acknowledge-risk",
        "--fail-on",
        "p99=0ms",
    ]);
    assert_eq!(code, 2);
}

#[test]
fn exits_one_on_a_missing_scenario() {
    let target = serve();
    let code = lat(&[
        &target,
        "--scenario",
        "this-scenario-does-not-exist.json",
        "-c",
        "1",
        "-d",
        "1s",
        "--no-tui",
        "--unlimited",
        "--acknowledge-risk",
    ]);
    assert_eq!(code, 1);
}

#[test]
fn exits_sixty_four_on_an_unknown_flag() {
    assert_eq!(lat(&["--definitely-not-a-flag"]), 64);
}

#[test]
fn json_report_redacts_the_target_query() {
    let target = format!("{}?token=SUPERSECRET", serve());
    let dir = std::env::temp_dir().join(format!("lat-json-redact-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let report = dir.join("report.json");
    let code = lat(&[
        &target,
        "-c",
        "1",
        "-d",
        "1s",
        "--no-tui",
        "--unlimited",
        "--acknowledge-risk",
        "--json",
        report.to_str().unwrap(),
    ]);
    assert_eq!(code, 0);
    let body = std::fs::read_to_string(&report).unwrap();
    assert!(
        !body.contains("SUPERSECRET"),
        "the JSON report leaked the query-string secret"
    );
    assert!(
        body.contains("redacted"),
        "the report has no redaction marker"
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn exits_sixty_four_on_a_semantic_flag_error() {
    let code = lat(&["http://127.0.0.1/", "--ws-message", "hi", "-d", "1s"]);
    assert_eq!(code, 64);
}
