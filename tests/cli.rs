use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    process::{Command, Stdio},
    time::Duration,
};

fn cli(args: &[&str], input: &str, exit: i32) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_intus"))
        .arg("--json")
        .args(args)
        .env_remove("INTUS_RPC_URL")
        .env_remove("ALL_PROXY")
        .env_remove("HTTP_PROXY")
        .env_remove("http_proxy")
        .env_remove("all_proxy")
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
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(exit), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["schema_version"], 1);
    v
}
fn sample() -> Value {
    serde_json::from_str(include_str!("../fixtures/revert.json")).unwrap()
}
fn trace(v: Value) -> Value {
    cli(&["trace", "--file", "-"], &v.to_string(), 0)["report"].take()
}

#[test]
fn hash_validation() {
    let h = format!("0x{}", "ab".repeat(32));
    assert_eq!(cli(&["check", &h], "", 0)["tx_hash"], h);
    assert_eq!(
        cli(&["check", "0x1234"], "", 2)["code"],
        "invalid_arguments"
    );
    assert_eq!(cli(&["trace", &h], "", 2)["code"], "invalid_endpoint");
}
#[test]
fn propagated_panic() {
    let v = trace(json!({"result":sample()}));
    assert_eq!(v["diagnosis"]["candidate_path"], "0.1");
    assert_eq!(
        v["diagnosis"]["frame"]["decoded"]["reason"],
        "arithmetic overflow or underflow"
    );
    assert_eq!(v["frames"][1]["revert_data"], "0xdeadbeef");
    assert_eq!(v["frames"][0]["gas_used"], "4660");
    let brief = cli(
        &["trace", "--file", "fixtures/revert.json", "--summary"],
        "",
        0,
    );
    assert!(brief["report"]["frames"].is_null());
    assert_eq!(brief["report"]["diagnosis"], v["diagnosis"]);
}
#[test]
fn caught_reverts_do_not_fail_transaction() {
    let mut f = sample();
    f["error"] = Value::Null;
    let v = trace(f);
    assert_eq!(v["status"], "success");
    assert_eq!(v["failed_count"], 2);
    assert!(v["diagnosis"].is_null());
}
#[test]
fn wrapped_empty_and_ambiguous_errors() {
    let mut f = sample();
    f["calls"][0] = f["calls"][1].clone();
    assert_eq!(
        trace(f.clone())["diagnosis"]["evidence"],
        "ambiguous_children"
    );
    f["output"] = json!("0x12345678");
    assert_eq!(
        trace(f.clone())["diagnosis"]["evidence"],
        "unmatched_child_failure"
    );
    f["output"] = json!("0x");
    f["calls"][0]["output"] = json!("0x");
    assert_eq!(trace(f)["diagnosis"]["candidate_path"], "0");
}
#[test]
fn solidity_string_and_malformed_payload() {
    let mut f = sample();
    f["output"] = json!(format!(
        "0x08c379a0{:064x}{:064x}{:0<64}",
        32, 4, "6e6f7065"
    ));
    assert_eq!(
        trace(f.clone())["diagnosis"]["frame"]["decoded"]["reason"],
        "nope"
    );
    f["output"] = json!("0x08c379a0ff");
    assert!(trace(f)["diagnosis"]["frame"]["decoded"].is_null());
}
#[test]
fn abi_artifact_and_large_integer() {
    let mut f = sample();
    f["input"] = json!("0x18160ddd");
    let selector = alloy::primitives::keccak256("Limit(uint256)");
    f["output"] = json!(format!(
        "0x{}{}",
        alloy::primitives::hex::encode(&selector[..4]),
        "ff".repeat(32)
    ));
    let v = cli(
        &["trace", "--file", "-", "--abi", "fixtures/test-abi.json"],
        &f.to_string(),
        0,
    );
    let row = &v["report"]["frames"][0];
    assert_eq!(row["function"], "totalSupply()");
    assert_eq!(
        row["decoded"]["arguments"][0],
        alloy::primitives::U256::MAX.to_string()
    );
}
#[test]
fn invalid_input() {
    assert_eq!(
        cli(&["trace", "--file", "-"], "{}", 2)["code"],
        "invalid_trace"
    );
    assert_eq!(
        cli(&["trace", "--file", "-"], "{", 2)["code"],
        "invalid_json"
    );
}
#[test]
fn rpc_roundtrip() {
    for (body, exit) in [
        (json!({"result":sample()}), 0),
        (json!({"error":{"code":-32601,"message":"secret"}}), 4),
        (json!({"error":{"code":-32005}}), 3),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/secret", listener.local_addr().unwrap());
        let hash = format!("0x{}", "aa".repeat(32));
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&socket);
            let mut len = 0;
            loop {
                let mut line = String::new();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                if line.trim().is_empty() {
                    break;
                }
                if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                    len = n.trim().parse().unwrap()
                }
            }
            let mut buf = vec![0; len];
            reader.read_exact(&mut buf).unwrap();
            let mut value = body;
            value["jsonrpc"] = json!("2.0");
            value["id"] = json!(1);
            let payload = value.to_string();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                payload.len(),
                payload
            )
            .unwrap();
            serde_json::from_slice::<Value>(&buf).unwrap()
        });
        let v = cli(&["trace", &hash, "--rpc-url", &url], "", exit);
        assert_eq!(
            server.join().unwrap(),
            json!({"method":"debug_traceTransaction","params":[hash,{"tracer":"callTracer"}],"id":1,"jsonrpc":"2.0"})
        );
        assert!(!v.to_string().contains("secret"));
        if exit == 0 {
            assert_eq!(v["report"]["tx_hash"], hash)
        } else {
            assert_eq!(v["retryable"], exit == 3)
        }
    }
}

#[test]
fn allowance_and_out_of_gas() {
    let mut f = sample();
    f["output"] = json!(format!("0xfb8f41b2{:064x}{:064x}{:064x}", 1, 500, 1000));
    assert!(
        trace(f.clone())["diagnosis"]["frame"]["decoded"]["reason"]
            .as_str()
            .unwrap()
            .contains("available 500, required 1000")
    );
    f["error"] = json!("out of gas");
    f["output"] = Value::Null;
    assert_eq!(trace(f)["status"], "failed");
}
