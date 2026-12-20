use crate::{source, trace::Frame};
use alloy::{
    json_abi::JsonAbi,
    primitives::{Address, TxHash, U64},
};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

#[derive(clap::Args)]
pub struct Options {
    /// Fetch verified ABIs from Sourcify for unique call targets
    #[arg(long)]
    pub auto_abi: bool,
    /// Required for saved traces with --auto-abi. Live traces query eth_chainId
    #[arg(long,requires="file",value_parser=clap::value_parser!(u64).range(1..))]
    pub chain_id: Option<u64>,
    /// Override the Sourcify server base URL
    #[arg(long, requires = "auto_abi")]
    pub sourcify_url: Option<String>,
    /// Also inspect historical proxy state via RPC
    #[arg(long, requires = "tx_hash")]
    pub resolve_proxy: bool,
}

#[derive(Default, Serialize, JsonSchema)]
pub struct Metadata {
    pub network: Option<String>,
    pub chain_id: Option<String>,
    pub block_number: Option<String>,
    pub verified_abis: Vec<String>,
    pub warnings: Vec<Warning>,
}
#[derive(Serialize, JsonSchema)]
pub struct Warning {
    pub code: String,
    pub address: Option<String>,
}
impl Metadata {
    pub fn warn(&mut self, code: &str, address: Option<Address>) {
        self.warnings.push(Warning {
            code: code.into(),
            address: address.map(|a| a.to_string()),
        });
    }
}

fn fetch(
    agent: &ureq::Agent,
    base: &str,
    chain: u64,
    address: Address,
) -> Result<JsonAbi, &'static str> {
    let mut response = agent
        .get(format!(
            "{}/v2/contract/{chain}/{address}?fields=abi",
            base.trim_end_matches('/')
        ))
        .call()
        .map_err(|e| match e {
            ureq::Error::StatusCode(404) => "abi_not_found",
            ureq::Error::StatusCode(429) => "abi_rate_limited",
            _ => "abi_unavailable",
        })?;
    let mut v: Value = response
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_json()
        .map_err(|_| "abi_invalid")?;
    if !matches!(v["match"].as_str(), Some("match" | "exact_match")) {
        return Err("abi_not_verified");
    }
    if v["address"]
        .as_str()
        .and_then(|s| s.parse::<Address>().ok())
        != Some(address)
        || v["chainId"]
            .as_str()
            .and_then(|s| s.parse::<u64>().ok())
            .or_else(|| v["chainId"].as_u64())
            != Some(chain)
    {
        return Err("abi_wrong_identity");
    }
    serde_json::from_value(v["abi"].take()).map_err(|_| "abi_invalid")
}

pub fn prepare(
    opts: Options,
    hash: Option<TxHash>,
    rpc: Option<String>,
    frame: &mut Frame,
    cache: &mut HashMap<Address, JsonAbi>,
) -> Metadata {
    let mut meta = Metadata::default();
    if opts.resolve_proxy
        && let Some(hash) = hash
    {
        crate::proxy::resolve(frame, hash, &rpc, &mut meta);
    }
    let id = opts.chain_id.or_else(|| hash.and_then(|_| chain_id(&rpc)));
    let Some(chain) = id else {
        if hash.is_some() {
            meta.warn("chain_id_unavailable", None)
        }
        return meta;
    };
    meta.network = Some(crate::config::network(chain));
    meta.chain_id = Some(chain.to_string());
    if !opts.auto_abi {
        return meta;
    }
    let base = opts
        .sourcify_url
        .as_deref()
        .unwrap_or("https://sourcify.dev/server");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(6)))
        .max_redirects(0)
        .build()
        .into();
    let mut seen = HashSet::new();
    let start = Instant::now();
    for address in frame.targets() {
        if !seen.insert(address) {
            continue;
        }
        if seen.len() > 32 || start.elapsed() > Duration::from_secs(20) {
            meta.warn("abi_budget_exhausted", None);
            break;
        }
        match fetch(&agent, base, chain, address) {
            Ok(abi) => {
                cache.insert(address, abi);
                meta.verified_abis.push(address.to_string());
            }
            Err(code) => {
                meta.warn(code, Some(address));
                if code == "abi_rate_limited" {
                    break;
                }
            }
        }
    }
    meta
}
pub fn chain_id(rpc: &Option<String>) -> Option<u64> {
    let v = source::request(rpc.clone(), "eth_chainId", json!([])).ok()?;
    serde_json::from_value::<U64>(v["result"].clone())
        .ok()
        .map(|v| v.to::<u64>())
}
