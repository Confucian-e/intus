//! Optional smoke test. Set INTUS_RPC_URL to a mainnet provider with callTracer.
use serde_json::Value;
use std::process::Command;

#[test]
#[ignore = "needs historical Ethereum RPC with debug_traceTransaction"]
fn mainnet_swaps() {
    assert!(std::env::var_os("INTUS_RPC_URL").is_some());
    for (hash, status, gas) in [
        (
            "0xfd1d16f41af8fa623da2cd596b102b0a7d668fc19723b3e3fef3fe89b3d8fd20",
            "reverted",
            "178227",
        ),
        (
            "0xef70fc0edc2fcab2d6a4e5e0b4b5d95e3da705ac8b0c39a9f950d15b7fb843f0",
            "success",
            "72512",
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_intus"))
            .args([
                hash,
                "--chain",
                "ethereum",
                "--no-auto-abi",
                "--no-resolve-proxy",
                "--no-tokens",
                "--json",
            ])
            .output()
            .unwrap();
        let v: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(output.status.success(), "{}", v["code"]);
        assert!(output.stderr.is_empty());
        let report = &v["report"];
        assert_eq!(report["status"], status);
        assert_eq!(report["gas_used"], gas);
        assert_eq!(report["tx_hash"], hash);
        if status == "reverted" {
            assert_eq!(report["diagnosis"]["frame"]["revert_data"], "0xf32bec2f");
            assert_eq!(report["diagnosis"]["candidate_path"], "0.0.0.0");
        } else {
            assert!(report["diagnosis"].is_null());
        }
    }
}
