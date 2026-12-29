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
        .env_remove("ETHERSCAN_API_KEY")
        .env_remove("INTUS_CONFIG")
        .env(
            "XDG_CONFIG_HOME",
            std::env::current_dir().unwrap().join("target/empty-config"),
        )
        .env(
            "XDG_CACHE_HOME",
            std::env::current_dir().unwrap().join("target/test-cache"),
        )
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
            socket.set_nonblocking(false).unwrap();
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

fn transfer() -> Value {
    serde_json::from_str(include_str!("../fixtures/transfer.json")).unwrap()
}

fn with_abi(f: Value) -> Value {
    cli(
        &[
            "trace",
            "--file",
            "-",
            "--abi",
            "fixtures/transfer-abi.json",
        ],
        &f.to_string(),
        0,
    )["report"]["frames"][0]
        .take()
}
#[test]
fn scoped_decoding() {
    let mut f = transfer();
    let row = with_abi(f.clone());
    assert_eq!(
        row["arguments"][1],
        json!({"name":"wad","type":"uint256","value":"42"})
    );
    assert_eq!(row["returns"][0]["value"], true);
    f["error"] = json!("execution reverted");
    assert!(with_abi(f.clone())["returns"].is_null());
    f["error"] = Value::Null;
    f["output"] = json!("0x11");
    assert!(with_abi(f.clone())["returns"].is_null());
    f["input"] = json!("0xa9059cbbff");
    assert!(with_abi(f)["arguments"].is_null());
}
const IMPL: &str = "0x3333333333333333333333333333333333333333";
fn forwarded() -> Value {
    let mut f = transfer();
    let mut child = f.clone();
    child["type"] = json!("DELEGATECALL");
    child["from"] = f["to"].clone();
    child["to"] = json!(IMPL);
    f["calls"] = json!([child]);
    f
}
#[test]
fn proxy_detection_requires_unambiguous_forwarding() {
    let mut f = forwarded();
    assert_eq!(trace(f.clone())["frames"][0]["implementation"], IMPL);
    f["calls"][0]["input"] = json!("0x");
    assert!(trace(f)["frames"][0]["implementation"].is_null());
    let mut f = forwarded();
    f["calls"] = json!([f["calls"][0], f["calls"][0]]);
    assert!(trace(f)["frames"][0]["implementation"].is_null());
}
#[test]
fn file_chain_required() {
    assert_eq!(
        cli(&["trace", "--file", "-", "--auto-abi"], "", 2)["code"],
        "missing_chain_id"
    );
}

// Serve a bounded sequence of RPC and explorer responses, checking every request.
fn mock(responses: Vec<(&'static str, Value)>) -> (String, std::thread::JoinHandle<Vec<Value>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let handle = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for (method, body) in responses {
            let deadline = std::time::Instant::now() + Duration::from_secs(8);
            let mut socket = loop {
                if let Ok((s, _)) = listener.accept() {
                    break s;
                }
                assert!(std::time::Instant::now() < deadline, "missing {method}");
                std::thread::sleep(Duration::from_millis(5));
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&socket);
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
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
            let payload = if method == "GET" {
                assert!(
                    first.starts_with("GET /v2/contract/1/")
                        && first.contains("?fields=abi,compilation ")
                );
                seen.push(json!(first));
                body
            } else {
                let mut buf = vec![0; len];
                reader.read_exact(&mut buf).unwrap();
                let req: Value = serde_json::from_slice(&buf).unwrap();
                assert_eq!(req["method"], method);
                seen.push(req["params"].clone());
                json!({"jsonrpc":"2.0","id":1,"result":body})
            }
            .to_string();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                payload.len(),
                payload
            )
            .unwrap();
        }
        seen
    });
    (url, handle)
}

#[test]
fn auto_abi_scoped_and_deduplicated() {
    let mut f = forwarded();
    let mut sibling = transfer();
    sibling["to"] = json!("0x4444444444444444444444444444444444444444");
    f["calls"] = json!([f["calls"][0], sibling]);
    let abi: Value = serde_json::from_str(include_str!("../fixtures/transfer-abi.json")).unwrap();
    let verified = json!({"compilation":{"name":"ExampleToken"},"match":"exact_match","abi":abi,"address":IMPL,"chainId":"1"});
    let (url, server) = mock(vec![
        ("debug_traceTransaction", f),
        ("eth_chainId", json!("0x1")),
        ("GET", verified.clone()),
        ("GET", json!({"match":null})),
        ("GET", verified),
    ]);
    let hash = format!("0x{}", "af".repeat(32));
    let v = cli(
        &[
            "trace",
            &hash,
            "--rpc-url",
            &url,
            "--auto-abi",
            "--sourcify-url",
            &url,
        ],
        "",
        0,
    );
    let seen = server.join().unwrap();
    assert!(seen[2].as_str().unwrap().contains(IMPL));
    let report = &v["report"];
    assert_eq!(report["frames"][0]["contract"], "ExampleToken");
    assert_eq!(report["enrichment"]["verified_abis"], json!([IMPL]));
    assert_eq!(
        report["enrichment"]["warnings"][0]["code"],
        "abi_not_verified"
    );
    assert_eq!(
        report["enrichment"]["warnings"][1]["code"],
        "abi_wrong_identity"
    );
    assert_eq!(report["frames"][0]["returns"][0]["value"], true);
    assert_eq!(report["frames"][1]["arguments"][1]["value"], "42");
    assert!(report["frames"][2]["function"].is_null());
}
#[test]
fn historical_proxy_variants() {
    let word = json!(format!("0x{}{}", "00".repeat(12), &IMPL[2..]));
    let zero = json!(format!("0x{}", "00".repeat(32)));
    let clone = json!(format!(
        "0x363d3d373d3d3d363d73{}5af43d82803e903d91602b57fd5bf3",
        &IMPL[2..]
    ));
    let beacon = json!(format!("0x{}{}", "00".repeat(12), "44".repeat(20)));
    for (kind, requests) in [
        ("erc1167_block_end", vec![("eth_getCode", clone)]),
        (
            "erc1967_block_end",
            vec![
                ("eth_getCode", json!("0x6001")),
                ("eth_getStorageAt", word.clone()),
            ],
        ),
        (
            "beacon_block_end",
            vec![
                ("eth_getCode", json!("0x6001")),
                ("eth_getStorageAt", zero),
                ("eth_getStorageAt", beacon),
                ("eth_call", word),
            ],
        ),
    ] {
        let mut responses = vec![
            ("debug_traceTransaction", transfer()),
            ("eth_getTransactionReceipt", json!({"blockNumber":"0x123"})),
        ];
        responses.extend(requests);
        responses.push(("eth_chainId", json!("0x1")));
        let (url, server) = mock(responses);
        let hash = format!("0x{}", "aa".repeat(32));
        let v = cli(
            &["trace", &hash, "--rpc-url", &url, "--resolve-proxy"],
            "",
            0,
        );
        let requests = server.join().unwrap();
        for params in &requests[2..requests.len() - 1] {
            assert_eq!(params.as_array().unwrap().last().unwrap(), "0x123")
        }
        if requests.len() > 4 {
            assert_eq!(
                requests[3][1],
                "0x360894a13ba1a3210667c828492db98dca3e2076cc3735a920a3ca505d382bbc"
            );
        }
        let row = &v["report"]["frames"][0];
        assert_eq!(row["implementation"], IMPL);
        assert_eq!(row["implementation_evidence"], kind);
    }
}

#[test]
fn proxy_bubbles_verified_error_without_selector() {
    let mut f = forwarded();
    let data =
        alloy::primitives::hex::encode_prefixed(&alloy::primitives::keccak256("Denied()")[..4]);
    f["input"] = json!("0x");
    f["error"] = json!("execution reverted");
    f["output"] = json!(data);
    f["calls"][0]["input"] = json!("0x");
    f["calls"][0]["error"] = json!("execution reverted");
    f["calls"][0]["output"] = json!(data);
    let verified = json!({"match":"match","abi":[{"type":"error","name":"Denied","inputs":[]}],"address":IMPL,"chainId":"1"});
    let (url, server) = mock(vec![("GET", verified), ("GET", json!({"match":null}))]);
    let v = cli(
        &[
            "trace",
            "--file",
            "-",
            "--chain-id",
            "1",
            "--auto-abi",
            "--sourcify-url",
            &url,
        ],
        &f.to_string(),
        0,
    );
    server.join().unwrap();
    assert_eq!(v["report"]["diagnosis"]["candidate_path"], "0.0");
    assert_eq!(v["report"]["frames"][0]["decoded"]["signature"], "Denied()");
}

#[test]
fn nested_source_location_in_summary() {
    let v = cli(
        &[
            "trace",
            "--file",
            "fixtures/source-map/trace.json",
            "--build-info",
            "fixtures/source-map/build-info.json",
            "--opcodes",
            "fixtures/source-map/opcodes.json",
            "--runtime-code",
            "fixtures/source-map/code.json",
            "--summary",
        ],
        "",
        0,
    );
    let d = &v["report"]["diagnosis"];
    assert_eq!(d["candidate_path"], "0.0");
    assert_eq!(d["location"]["line"], 5);
    assert_eq!(d["location"]["column"], 9);
    assert_eq!(d["location"]["pc"], 140);
    assert_eq!(d["location"]["snippet"], "require(amount <= 10, \"limit\")");
    assert_eq!(d["location"]["code_source"], "file");
    assert!(v["report"]["frames"].is_null());
}

#[test]
fn source_mismatch_preserves_diagnosis() {
    for (steps, code, input, warning) in [
        (
            "fixtures/source-map/opcodes.json",
            "-",
            r#""0x6000""#,
            "bytecode_mismatch",
        ),
        (
            "-",
            "fixtures/source-map/code.json",
            r#"{"structLogs":[{"depth":1,"op":"REVERT","pc":170}]}"#,
            "opcode_path_mismatch",
        ),
    ] {
        let v = cli(
            &[
                "trace",
                "--file",
                "fixtures/source-map/trace.json",
                "--build-info",
                "fixtures/source-map/build-info.json",
                "--opcodes",
                steps,
                "--runtime-code",
                code,
            ],
            input,
            0,
        );
        let report = &v["report"];
        assert_eq!(report["enrichment"]["warnings"][0]["code"], warning);
        assert!(report["diagnosis"].get("location").is_none());
        assert_eq!(report["diagnosis"]["frame"]["decoded"]["reason"], "limit");
    }
}

#[test]
fn live_source_mapping_uses_candidate_code() {
    let trace: Value =
        serde_json::from_str(include_str!("../fixtures/source-map/trace.json")).unwrap();
    let target = trace["calls"][0]["to"].clone();
    let steps = serde_json::from_str(include_str!("../fixtures/source-map/opcodes.json")).unwrap();
    let code = serde_json::from_str(include_str!("../fixtures/source-map/code.json")).unwrap();
    let (url, server) = mock(vec![
        ("debug_traceTransaction", trace),
        ("eth_chainId", json!("0x1")),
        ("debug_traceTransaction", steps),
        ("eth_getTransactionReceipt", json!({"blockNumber":"0xabc"})),
        ("eth_getCode", code),
    ]);
    let hash = format!("0x{}", "dd".repeat(32));
    let v = cli(
        &[
            "trace",
            &hash,
            "--rpc-url",
            &url,
            "--build-info",
            "fixtures/source-map/build-info.json",
        ],
        "",
        0,
    );
    let seen = server.join().unwrap();
    assert_eq!(seen[2][1]["disableStack"], true);
    assert_eq!(seen[4][0].as_str().unwrap().to_lowercase(), target);
    assert_eq!(seen[4][1], "0xabc");
    assert_eq!(
        v["report"]["diagnosis"]["location"]["code_source"],
        "block_end"
    );
}

#[test]
fn malformed_opcodes_report_json_error() {
    let v = cli(
        &[
            "trace",
            "--file",
            "fixtures/source-map/trace.json",
            "--build-info",
            "fixtures/source-map/build-info.json",
            "--opcodes",
            "-",
        ],
        "[]",
        2,
    );
    assert_eq!(v["code"], "invalid_opcodes");
}

#[test]
fn shorthand_and_legacy_are_equivalent() {
    let opts = ["--file", "fixtures/revert.json", "--chain-id", "1"];
    let v = cli(&opts, "", 0);
    assert_eq!(v, cli(&[&["trace"][..], &opts].concat(), "", 0));
    assert_eq!(v["report"]["enrichment"]["network"], "Ethereum");
    assert_eq!(v["report"]["gas_used"], "4660");
}

#[test]
fn verify_network_before_tracing() {
    let (url, s) = mock(vec![("eth_chainId", json!("0x1"))]);
    let h = format!("0x{}", "bb".repeat(32));
    assert_eq!(
        cli(&[&h, "--rpc-url", &url, "--chain", "base"], "", 2)["code"],
        "chain_mismatch"
    );
    s.join().unwrap();
}

#[test]
fn contract_cache_reuses_verified_result() {
    let f = transfer();
    let verified = json!({"address":f["to"],"chainId":"1","match":"match","abi":[],"compilation":{"name":"WETH9"}});
    let (url, server) = mock(vec![("GET", verified)]);
    let args = [
        "--file",
        "fixtures/transfer.json",
        "--chain-id",
        "1",
        "--auto-abi",
        "--sourcify-url",
        &url,
    ];
    let first = cli(&args, "", 0);
    server.join().unwrap();
    assert_eq!(
        first["report"]["enrichment"]["contracts"][0]["cached"],
        false
    );
    let second = cli(&args, "", 0);
    assert_eq!(
        second["report"]["enrichment"]["contracts"][0]["cached"],
        true
    );
    assert_eq!(second["report"]["frames"][0]["contract"], "WETH9");
    let uncached = cli(&[&args[..], &["--no-cache"]].concat(), "", 0);
    assert!(uncached["report"]["frames"][0]["contract"].is_null());
}

#[test]
fn allowance_uses_proxy_at_receipt_block() {
    let mut f = forwarded();
    let payload = json!(format!(
        "0xfb8f41b2{:064x}{:064x}{:064x}",
        1, 500000000, 1000000000
    ));
    for path in ["", "/calls/0"] {
        let frame = f.pointer_mut(path).unwrap();
        frame["error"] = json!("execution reverted");
        frame["output"] = payload.clone();
        frame["input"] = json!(format!("0x23b872dd{:064x}{:064x}{:064x}", 1, 2, 1000000000));
    }
    let (url, s) = mock(vec![
        ("debug_traceTransaction", f.clone()),
        ("eth_chainId", json!("0x1")),
        ("eth_getTransactionReceipt", json!({"blockNumber":"0x12"})),
        ("eth_call", json!(format!("0x{:064x}", 6))),
        ("eth_call", json!(format!("0x{:0<64}", "55534443"))),
    ]);
    let hash = format!("0x{}", "cd".repeat(32));
    let v = cli(&[&hash, "--rpc-url", &url, "--summary"], "", 0);
    let seen = s.join().unwrap();
    for call in &seen[3..] {
        assert_eq!(
            call[0]["to"].as_str().unwrap().to_lowercase(),
            f["to"].as_str().unwrap().to_lowercase()
        );
        assert_eq!(call[1], "0x12");
    }
    let d = &v["report"]["diagnosis"];
    assert_eq!(d["amounts"]["shortfall"], "500000000");
    assert_eq!(d["amounts"]["formatted"]["shortfall"], "500");
    assert_eq!(d["amounts"]["formatted"]["required"], "1000");
    assert_eq!(d["frame"]["token"]["symbol"], "USDC");
    assert_eq!(d["frame"]["transfer_amount"]["formatted"], "1000");
    assert_eq!(d["candidate_path"], "0.0");
    let offline = trace(f);
    assert_eq!(offline["diagnosis"]["amounts"]["shortfall"], "500000000");
    assert!(offline["diagnosis"]["amounts"]["formatted"].is_null());
}

#[test]
fn terminal_context_and_tree_are_plain_when_piped() {
    let out = Command::new(env!("CARGO_BIN_EXE_intus"))
        .args([
            "--file",
            "fixtures/source-map/trace.json",
            "--build-info",
            "fixtures/source-map/build-info.json",
            "--opcodes",
            "fixtures/source-map/opcodes.json",
            "--runtime-code",
            "fixtures/source-map/code.json",
        ])
        .env("COLUMNS", "96")
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("└─ ")
            && text.contains("5 │         require")
            && text.contains("│         ^^^")
    );
    assert!(!text.contains('\x1b'));
}

#[test]
fn config_endpoint_and_override() {
    let hash = format!("0x{}", "55".repeat(32));
    let dir = std::env::current_dir().unwrap().join("target");
    let file = dir.join(format!("intus-config-{}.json", std::process::id()));
    for override_url in [false, true] {
        let (url, server) = mock(vec![
            ("eth_chainId", json!("0xa")),
            ("debug_traceTransaction", transfer()),
        ]);
        let default = "http://127.0.0.1:1/secret";
        let selected = if override_url { default } else { url.as_str() };
        let config = json!({"rpc_url":default,"networks":{"optimism":selected},"auto_abi":true,"etherscan_api_key":"private-test-token"});
        std::fs::write(&file, config.to_string()).unwrap();
        let mut args = vec![
            hash.as_str(),
            "--chain",
            "optimism",
            "--config",
            file.to_str().unwrap(),
            "--no-auto-abi",
        ];
        if override_url {
            args.extend(["--rpc-url", &url])
        }
        let v = cli(&args, "", 0);
        server.join().unwrap();
        assert_eq!(v["report"]["enrichment"]["network"], "Optimism");
        assert!(!v.to_string().contains("private-test-token"));
    }
    std::fs::remove_file(file).unwrap();
}

#[test]
fn nonstandard_token_falls_back_to_raw() {
    let mut f = transfer();
    f["error"] = json!("execution reverted");
    f["output"] = json!(format!("0xe450d38c{:064x}{:064x}{:064x}", 9, 3, 15));
    let (url, s) = mock(vec![
        ("debug_traceTransaction", f),
        ("eth_chainId", json!("0x1")),
        ("eth_getTransactionReceipt", json!({"blockNumber":"0xff"})),
        ("eth_call", json!("0x")),
    ]);
    let h = format!("0x{}", "dd".repeat(32));
    let v = cli(&[&h, "--rpc-url", &url], "", 0);
    s.join().unwrap();
    let r = &v["report"];
    assert!(r["diagnosis"]["amounts"]["formatted"].is_null());
    assert_eq!(r["diagnosis"]["amounts"]["shortfall"], "12");
    assert_eq!(
        r["enrichment"]["warnings"][0]["code"],
        "token_metadata_unavailable"
    );
}

fn encode_error(signature: &str, args: &[alloy::dyn_abi::DynSolValue]) -> String {
    use alloy::{dyn_abi::JsonAbiExt, json_abi::Error, primitives::hex};
    hex::encode_prefixed(
        Error::parse(signature)
            .unwrap()
            .abi_encode_input(args)
            .unwrap(),
    )
}

fn execution_failed(inner: &str) -> String {
    use alloy::{
        dyn_abi::DynSolValue as D,
        primitives::{U256, hex},
    };
    encode_error(
        "ExecutionFailed(uint256,bytes)",
        &[
            D::Uint(U256::MAX, 256),
            D::Bytes(hex::decode(inner).unwrap()),
        ],
    )
}

#[test]
fn wrapped_allowance_preserves_command_and_evidence_through_a_proxy() {
    let mut f = forwarded();
    let inner = format!("0xfb8f41b2{:064x}{:064x}{:064x}", 1, 100, 500);
    for path in ["", "/calls/0"] {
        let frame = f.pointer_mut(path).unwrap();
        frame["error"] = json!("execution reverted");
        frame["output"] = json!(inner);
    }
    let mut root = sample();
    root["calls"][1] = f;
    root["output"] = json!(execution_failed(&inner));
    let report = trace(root.clone());
    let d = &report["diagnosis"];
    assert_eq!(d["evidence"], "wrapped_revert_data");
    assert_eq!(d["candidate_path"], "0.1.0");
    assert_eq!(
        d["path"][0]["link"],
        json!({
            "kind":"wrapped_revert_data","signature":"ExecutionFailed(uint256,bytes)",
            "argument_index":1,"command_index":alloy::primitives::U256::MAX.to_string()
        })
    );
    assert_eq!(d["path"][1]["link"]["kind"], "matching_revert_data");
    assert!(d["path"][2]["link"].is_null());
    assert_eq!(d["amounts"]["shortfall"], "400");
    assert_eq!(d["explanation"]["code"], "erc20.insufficient_allowance");
    assert_eq!(report["frames"][1]["failure_role"], "uncertain");
    assert_eq!(report["frames"][2]["failure_role"], "propagated");
    assert_eq!(report["frames"][3]["failure_role"], "candidate");
    let brief = cli(&["--file", "-", "--summary"], &root.to_string(), 0);
    assert_eq!(brief["report"]["diagnosis"], *d);
}

#[test]
fn wrapped_error_validates_target_selector_and_reason_not_details() {
    use alloy::{dyn_abi::DynSolValue as D, primitives::hex};
    let mut root = sample();
    let child = &mut root["calls"][1];
    child["input"] = json!("0x01020304");
    let inner = hex::decode(child["output"].as_str().unwrap()).unwrap();
    root["output"] = json!(encode_error(
        "WrappedError(address,bytes4,bytes,bytes)",
        &[
            D::Address(child["to"].as_str().unwrap().parse().unwrap()),
            D::FixedBytes(
                alloy::primitives::B256::right_padding_from(&[1, 2, 3, 4]),
                4
            ),
            D::Bytes(inner),
            D::Bytes(hex!("deadbeef").to_vec()),
        ]
    ));
    let d = trace(root.clone())["diagnosis"].take();
    assert_eq!(d["candidate_path"], "0.1");
    assert_eq!(d["path"][0]["link"]["argument_index"], 2);
    for (key, value) in [
        ("input", "0x11111111"),
        ("to", "0x1111111111111111111111111111111111111111"),
    ] {
        let mut invalid = root.clone();
        invalid["calls"][1][key] = json!(value);
        assert_eq!(
            trace(invalid)["diagnosis"]["evidence"],
            "unmatched_child_failure"
        );
    }
}

#[test]
fn wrappers_stop_on_competing_missing_malformed_or_successful_matches() {
    let mut f = sample();
    let inner = f["output"].as_str().unwrap().to_owned();
    let outer = execution_failed(&inner);
    f["output"] = json!(outer);
    for competing in [&inner, &outer] {
        f["calls"][0]["output"] = json!(competing);
        let d = trace(f.clone())["diagnosis"].take();
        assert_eq!(d["evidence"], "ambiguous_children");
        assert_eq!(d["candidate_path"], "0");
    }
    f["calls"][0]["output"] = json!("0xdeadbeef");
    f["calls"][1]["error"] = Value::Null;
    assert_eq!(
        trace(f.clone())["diagnosis"]["evidence"],
        "unmatched_child_failure"
    );
    f["calls"][1]["error"] = json!("execution reverted");
    for data in [
        format!("{outer}00"),
        execution_failed("0x"),
        execution_failed("0x11223344"),
        outer.replacen("2c4029e9", "dead0000", 1),
    ] {
        f["output"] = json!(data);
        assert_eq!(
            trace(f.clone())["diagnosis"]["evidence"],
            "unmatched_child_failure"
        );
    }
}

#[test]
fn handled_subtree_and_ambiguous_stop_below_wrapped_path() {
    let mut f = sample();
    let mut branch = sample();
    branch["calls"][0] = branch["calls"][1].clone();
    f["output"] = json!(execution_failed(branch["output"].as_str().unwrap()));
    f["calls"][1] = branch;
    f["calls"][0] = sample();
    f["calls"][0]["error"] = Value::Null;
    let r = trace(f);
    let d = &r["diagnosis"];
    assert_eq!(d["candidate_path"], "0.1");
    assert_eq!(d["evidence"], "ambiguous_children");
    assert_eq!(d["path"][0]["link"]["kind"], "wrapped_revert_data");
    assert_eq!(r["frames"][2]["failure_role"], "handled");
    assert_eq!(r["frames"][3]["failure_role"], "handled");
    assert_eq!(r["frames"][5]["failure_role"], "uncertain");
}

#[test]
fn nft_access_and_swap_diagnostics_keep_arguments_exact() {
    use alloy::primitives::{U256, hex, keccak256};
    let mut f = sample();
    f["calls"] = json!([]);
    for (sig, words, code) in [
        (
            "ERC721IncorrectOwner(address,uint256,address)",
            vec![1, 42, 2],
            "erc721.incorrect_owner",
        ),
        (
            "ERC1155InsufficientBalance(address,uint256,uint256,uint256)",
            vec![1, 23, 43, 90],
            "erc1155.insufficient_balance",
        ),
        (
            "AccessControlUnauthorizedAccount(address,bytes32)",
            vec![2, 7],
            "access.missing_role",
        ),
        ("EnforcedPause()", vec![], "pausable.paused"),
        ("V3TooLittleReceived()", vec![], "swap.minimum_output"),
        (
            "ReturnAmountIsNotEnough(uint256,uint256)",
            vec![15, 10],
            "swap.minimum_output",
        ),
    ] {
        let mut data = hex::encode_prefixed(&keccak256(sig)[..4]);
        for word in words {
            data.push_str(&format!("{word:064x}"))
        }
        f["output"] = json!(data);
        let d = trace(f.clone())["diagnosis"].take();
        assert_eq!(d["explanation"]["code"], code);
        assert!(d["explanation"]["suggestion"].as_str().unwrap().len() > 10);
        assert_eq!(d["frame"]["decoded"]["signature"], sig);
        if code.starts_with("erc1155") {
            assert_eq!(d["amounts"]["shortfall"], "20");
            assert_eq!(d["amounts"]["token_id"], "90");
            assert!(d["amounts"]["formatted"].is_null());
        }
        if sig == "V3TooLittleReceived()" {
            assert!(d.get("swap_output").is_none())
        }
        if sig.starts_with("ReturnAmount") {
            assert_eq!(d["swap_output"]["minimum"], "10");
            assert!(d["swap_output"]["shortfall"].is_null())
        }
    }
    f["output"] = json!(format!("0x064a4ec6{:064x}{:064x}", 0, U256::MAX));
    assert_eq!(
        trace(f)["diagnosis"]["swap_output"]["shortfall"],
        U256::MAX.to_string()
    );
}

#[test]
fn compact_terminal_shows_only_failure_path_and_next_check() {
    let out=Command::new(env!("CARGO_BIN_EXE_intus"))
        .args(["--file","benchmarks/mainnet/0xa65e7809b6753ddda29076fd0571d89dcfdcc09b4f284fbc0b7894811a91e999.json","--summary"])
        .env_remove("INTUS_CONFIG").env("XDG_CONFIG_HOME","target/empty-config")
        .env("COLUMNS","100").output().unwrap();
    assert!(out.status.success());
    let s = String::from_utf8(out.stdout).unwrap();
    for part in [
        "Failure path",
        "Candidate 0.0",
        "ExecutionFailed command 0",
        "InvalidNonce()",
        "Next check",
    ] {
        assert!(s.contains(part), "{s}");
    }
    assert!(!s.contains("\nTrace\n"));
}
