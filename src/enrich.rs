use crate::{source, trace::Frame};
use alloy::{
    json_abi::JsonAbi,
    primitives::{Address, TxHash, U64},
};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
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
    pub contracts: Vec<Lookup>,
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
) -> Result<Contract, &'static str> {
    let mut response = agent
        .get(format!(
            "{}/v2/contract/{chain}/{address}?fields=abi,compilation",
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
    let abi = serde_json::from_value(v["abi"].take()).map_err(|_| "abi_invalid")?;
    Ok(Contract {
        name: v["compilation"]["name"].as_str().map(str::to_owned),
        abi,
        provider: "sourcify".into(),
    })
}

pub fn prepare(
    opts: Options,
    hash: Option<TxHash>,
    rpc: Option<String>,
    frame: &mut Frame,
    decoder: &mut crate::decode::Decoder,
    cfg: &crate::config::Config,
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
    let targets: Vec<_> = frame
        .targets()
        .into_iter()
        .filter(|a| seen.insert(*a))
        .collect();
    let key = cfg
        .etherscan_api_key
        .as_deref()
        .filter(|s| !s.is_empty() && opts.sourcify_url.is_none());
    let cache = crate::cache::Cache::new(cfg, chain, &format!("abi:{base}:{}", key.is_some()));
    let start = Instant::now();
    // Keep custom servers and rate-limited explorer fallback sequential.
    let width = if opts.sourcify_url.is_some() || key.is_some() {
        1
    } else {
        4
    };
    let lookup = |address: Address| {
        if let Some(hit) = cache.read::<Contract>(address) {
            return Ok((hit, true, false));
        }
        let contract = match fetch(&agent, base, chain, address) {
            Ok(c) => c,
            Err(code) => match key {
                Some(k) if code != "abi_rate_limited" => scan(&agent, k, chain, address)?,
                _ => return Err(code),
            },
        };
        let write_failed = cache.save(address, &contract).is_err();
        Ok((contract, false, write_failed))
    };
    if targets.len() > 32 {
        meta.warn("abi_budget_exhausted", None)
    }
    for batch in targets.iter().take(32).collect::<Vec<_>>().chunks(width) {
        if start.elapsed() > Duration::from_secs(20) {
            meta.warn("abi_budget_exhausted", None);
            break;
        }
        let results = std::thread::scope(|scope| {
            let handles: Vec<_> = batch
                .iter()
                .map(|&&a| scope.spawn(move || lookup(a)))
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or(Err("abi_unavailable")))
                .collect::<Vec<_>>()
        });
        let mut stop = false;
        for (&&address, result) in batch.iter().zip(results) {
            match result {
                Ok((c, cached, write_failed)) => {
                    if write_failed {
                        meta.warn("cache_write_failed", Some(address))
                    }
                    if let Some(name) = &c.name {
                        decoder.names.insert(address, name.clone());
                    }
                    decoder.remote.insert(address, c.abi);
                    meta.verified_abis.push(address.to_string());
                    meta.contracts.push(Lookup {
                        address: address.to_string(),
                        provider: c.provider,
                        name: c.name,
                        cached,
                    });
                }
                Err(code) => {
                    meta.warn(code, Some(address));
                    stop |= code == "abi_rate_limited";
                }
            }
        }
        if stop {
            break;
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

#[derive(serde::Deserialize, Serialize)]
struct Contract {
    name: Option<String>,
    abi: JsonAbi,
    provider: String,
}
#[derive(Serialize, JsonSchema)]
pub struct Lookup {
    address: String,
    name: Option<String>,
    provider: String,
    cached: bool,
}
fn parse_scan(mut data: Value) -> Result<Contract, &'static str> {
    if data["status"] != "1" {
        return Err(
            if data["result"]
                .as_str()
                .unwrap_or("")
                .to_ascii_lowercase()
                .contains("rate limit")
            {
                "abi_rate_limited"
            } else {
                "etherscan_unavailable"
            },
        );
    }
    let item = data
        .get_mut("result")
        .and_then(Value::as_array_mut)
        .and_then(|a| a.first_mut())
        .ok_or("abi_invalid")?;
    if item["SimilarMatch"]
        .as_str()
        .is_some_and(|s| !s.is_empty() && s != "0x0000000000000000000000000000000000000000")
    {
        return Err("abi_not_verified");
    }
    let abi = serde_json::from_str(item["ABI"].as_str().ok_or("abi_invalid")?)
        .map_err(|_| "abi_not_verified")?;
    Ok(Contract {
        name: item["ContractName"].as_str().map(str::to_owned),
        abi,
        provider: "etherscan".into(),
    })
}

fn scan(
    agent: &ureq::Agent,
    key: &str,
    chain: u64,
    address: Address,
) -> Result<Contract, &'static str> {
    let mut r = agent
        .get("https://api.etherscan.io/v2/api")
        .query("chainid", chain.to_string())
        .query("module", "contract")
        .query("action", "getsourcecode")
        .query("address", address.to_string())
        .query("apikey", key)
        .call()
        .map_err(|e| {
            if matches!(e, ureq::Error::StatusCode(429)) {
                "abi_rate_limited"
            } else {
                "etherscan_unavailable"
            }
        })?;
    parse_scan(
        r.body_mut()
            .with_config()
            .limit(8 * 1024 * 1024)
            .read_json()
            .map_err(|_| "abi_invalid")?,
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explorer_contract_and_throttling() {
        let mut v =
            json!({"status":"1","result":[{"ContractName":"Vault","ABI":"[]","SimilarMatch":""}]});
        assert_eq!(
            parse_scan(v.clone()).unwrap().name.as_deref(),
            Some("Vault")
        );
        v["result"][0]["SimilarMatch"] = json!("0xaabb");
        assert_eq!(parse_scan(v).err(), Some("abi_not_verified"));
        assert_eq!(
            parse_scan(json!({"status":"0","result":"Max rate limit reached"})).err(),
            Some("abi_rate_limited")
        );
    }
}
