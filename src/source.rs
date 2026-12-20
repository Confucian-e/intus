use crate::{Result, fail, trace::Frame};
use alloy::primitives::TxHash;
use serde_json::{Value, json};
use std::{io::Read, path::PathBuf, sync::LazyLock, time::Duration};

const LIMIT: u64 = 32 * 1024 * 1024;

pub fn local(path: PathBuf) -> Result<Value> {
    let reader: Box<dyn Read> = if path.as_os_str() == "-" {
        Box::new(std::io::stdin())
    } else {
        Box::new(
            std::fs::File::open(path)
                .map_err(|_| fail("file_error", "Cannot open input file.", 2))?,
        )
    };
    let mut buf = Vec::new();
    reader
        .take(LIMIT + 1)
        .read_to_end(&mut buf)
        .map_err(|_| fail("file_error", "Cannot read input.", 2))?;
    if buf.len() as u64 > LIMIT {
        return Err(fail("too_large", "Input exceeds 32 MiB.", 2));
    }
    serde_json::from_slice(&buf).map_err(|_| {
        fail(
            "invalid_json",
            "Expected valid JSON within the nesting limit.",
            2,
        )
    })
}

pub fn request(url: Option<String>, method: &str, params: Value) -> Result<Value> {
    let url = url
        .or_else(|| std::env::var("INTUS_RPC_URL").ok())
        .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
        .ok_or(fail(
            "invalid_endpoint",
            "Set INTUS_RPC_URL to an HTTP(S) endpoint.",
            2,
        ))?;
    static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
        ureq::Agent::config_builder()
            .max_redirects(0)
            .build()
            .into()
    });
    let timeout = if method == "debug_traceTransaction" {
        30
    } else {
        6
    };
    let mut response = AGENT
        .post(&url)
        .config()
        .timeout_global(Some(Duration::from_secs(timeout)))
        .build()
        .send_json(json!({
            "jsonrpc":"2.0","id":1,"method":method,
            "params":params
        }))
        .map_err(|e| match e {
            ureq::Error::StatusCode(429 | 500..=599) => {
                fail("rpc_busy", "Provider unavailable or rate limited.", 3)
            }
            ureq::Error::StatusCode(_) => {
                fail("http_error", "Check provider permissions and endpoint.", 4)
            }
            ureq::Error::BadUri(_) => fail("invalid_endpoint", "Invalid RPC URL.", 2),
            _ => fail("transport_error", "RPC connection failed or timed out.", 3),
        })?;
    let value: Value = response
        .body_mut()
        .with_config()
        .limit(LIMIT)
        .read_json()
        .map_err(|_| {
            fail(
                "invalid_response",
                "Expected JSON response up to 32 MiB.",
                4,
            )
        })?;
    if value["jsonrpc"] != "2.0"
        || value["id"] != 1
        || !(value.get("result").is_some() ^ value.get("error").is_some())
    {
        return Err(fail(
            "invalid_response",
            "Malformed or unmatched JSON-RPC response.",
            4,
        ));
    }
    Ok(value)
}

pub fn read(hash: Option<TxHash>, file: Option<PathBuf>, url: Option<String>) -> Result<Frame> {
    let mut data = match (file, hash) {
        (Some(path), None) => local(path)?,
        (None, Some(hash)) => request(
            url,
            "debug_traceTransaction",
            json!([hash,{"tracer":"callTracer"}]),
        )?,
        _ => {
            return Err(fail(
                "invalid_arguments",
                "Specify a transaction hash or --file.",
                2,
            ));
        }
    };
    if data["error"].is_object() {
        return Err(match data["error"]["code"].as_i64() {
            Some(-32601) => fail(
                "method_unavailable",
                "Use a provider supporting debug_traceTransaction and callTracer.",
                4,
            ),
            Some(-32005) => fail("rpc_busy", "RPC provider limit reached.", 3),
            _ => fail(
                "rpc_error",
                "Provider rejected the trace request. Check network, transaction and debug API access.",
                4,
            ),
        });
    }
    if let Some(result) = data.get_mut("result") {
        data = result.take()
    }
    if data.is_null() {
        return Err(fail(
            "no_trace",
            "No trace returned. Check the transaction and network.",
            4,
        ));
    }
    serde_json::from_value(data).map_err(|_| {
        fail(
            "invalid_trace",
            "Expected a Geth callTracer frame with type, from and input.",
            if hash.is_some() { 4 } else { 2 },
        )
    })
}
