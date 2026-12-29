//! Frozen public Ethereum calls. See benchmarks/README.md for selection and labels.
use alloy::primitives::TxHash;
use serde::Deserialize;
use serde_json::Value;
use std::{collections::HashSet, process::Command};

#[derive(Deserialize)]
struct Case {
    hash: TxHash,
    status: String,
    path: Option<String>,
    evidence: Option<String>,
    code: Option<String>,
    shortfall: Option<String>,
}

fn analyze(hash: TxHash, summary: bool) -> (Value, usize) {
    let mut cli = Command::new(env!("CARGO_BIN_EXE_intus"));
    cli.env_remove("INTUS_CONFIG")
        .env("XDG_CONFIG_HOME", "target/empty-config")
        .args([
            "--file",
            &format!("benchmarks/mainnet/{hash}.json"),
            "--json",
        ]);
    if summary {
        cli.arg("--summary");
    }
    let out = cli.output().unwrap();
    let mut v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["kind"], "trace", "{hash}: {v}");
    assert!(out.status.success() && out.stderr.is_empty());
    (v["report"].take(), out.stdout.len())
}

#[test]
fn mainnet_diagnoses() {
    let cases: Vec<Case> = serde_json::from_str(include_str!("../benchmarks/cases.json")).unwrap();
    let mut seen = HashSet::new();
    let (mut failures, mut decoded, mut uncertain, mut wrapped) = (0, 0, 0, 0);
    let (mut summary_bytes, mut full_bytes) = (0, 0);
    assert!(!cases.is_empty());
    for case in &cases {
        let h = case.hash;
        assert!(seen.insert(h), "duplicate {h}");
        let (brief, small) = analyze(h, true);
        let (full, large) = analyze(h, false);
        summary_bytes += small;
        full_bytes += large;
        assert_eq!(brief["status"], case.status, "{h}");
        assert!(brief["frames"].is_null());
        let d = &brief["diagnosis"];
        assert_eq!(d, &full["diagnosis"], "{h}");
        if case.status == "success" {
            assert!(d.is_null(), "{h}");
            continue;
        }
        failures += 1;
        assert_eq!(d["candidate_path"].as_str(), case.path.as_deref(), "{h}");
        assert_eq!(d["evidence"].as_str(), case.evidence.as_deref(), "{h}");
        assert_eq!(
            d["explanation"]["code"].as_str(),
            case.code.as_deref(),
            "{h}"
        );
        let amount = d["amounts"]["shortfall"]
            .as_str()
            .or(d["swap_output"]["shortfall"].as_str());
        assert_eq!(amount, case.shortfall.as_deref(), "{h}");
        let hops = d["path"].as_array().unwrap();
        assert_eq!(hops.last().unwrap()["path"], d["candidate_path"]);
        assert_eq!(hops.len(), case.path.as_ref().unwrap().split('.').count());
        decoded += usize::from(d["frame"]["decoded"].is_object());
        uncertain += usize::from(matches!(
            d["evidence"].as_str(),
            Some("unmatched_child_failure" | "ambiguous_children")
        ));
        wrapped += usize::from(d["evidence"] == "wrapped_revert_data");
    }
    println!(
        "{} cases, {failures} failures, {decoded} decoded candidates, {wrapped} wrapped paths, {uncertain} uncertain stops",
        cases.len()
    );
    println!("JSON bytes for all cases: {summary_bytes} summary / {full_bytes} full");
}
