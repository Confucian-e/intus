use crate::{Result, fail, source};
use serde::Deserialize;
use std::{collections::HashMap, env, path::PathBuf};

const CHAINS: &[(u64, &str)] = &[
    (1, "Ethereum"),
    (10, "Optimism"),
    (56, "BSC"),
    (100, "Gnosis"),
    (137, "Polygon"),
    (324, "ZKsync"),
    (8453, "Base"),
    (42161, "Arbitrum"),
    (43114, "Avalanche"),
    (59144, "Linea"),
    (534352, "Scroll"),
    (11155111, "Sepolia"),
    (31337, "Local"),
    (84532, "Base-Sepolia"),
    (421614, "Arbitrum-Sepolia"),
];

pub fn network(id: u64) -> String {
    CHAINS
        .iter()
        .find(|c| c.0 == id)
        .map(|c| c.1.to_owned())
        .unwrap_or_else(|| format!("Chain {id}"))
}
pub fn chain(s: &str) -> std::result::Result<u64, String> {
    CHAINS
        .iter()
        .find(|c| c.1.eq_ignore_ascii_case(s))
        .map(|c| c.0)
        .or_else(|| s.parse().ok().filter(|id| *id > 0))
        .ok_or_else(|| "Use a known network or positive chain ID".into())
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub rpc_url: Option<String>,
    pub networks: HashMap<String, String>,
    pub tokens: bool,
    pub auto_abi: bool,
    pub resolve_proxy: bool,
    pub etherscan_api_key: Option<String>,
    pub cache_dir: Option<PathBuf>,
    pub no_cache: bool,
}

pub fn user_dir(kind: &str) -> Option<PathBuf> {
    let var = if kind == "config" {
        "XDG_CONFIG_HOME"
    } else {
        "XDG_CACHE_HOME"
    };
    env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(format!(".{kind}"))))
        .map(|p| p.join("intus"))
}
impl Config {
    pub fn load(explicit: Option<PathBuf>) -> Result<Self> {
        let path = explicit
            .or_else(|| env::var_os("INTUS_CONFIG").map(PathBuf::from))
            .or_else(|| {
                user_dir("config")
                    .map(|p| p.join("config.json"))
                    .filter(|p| p.is_file())
            });
        let mut c = if let Some(path) = path {
            if path.as_os_str() == "-" {
                return Err(fail(
                    "invalid_config",
                    "Provide a trusted configuration file path.",
                    2,
                ));
            }
            serde_json::from_value::<Self>(source::local(path)?)
                .map_err(|_| fail("invalid_config", "Expected an Intus JSON configuration.", 2))?
        } else {
            Self::default()
        };
        if let Ok(k) = env::var("ETHERSCAN_API_KEY") {
            c.etherscan_api_key = Some(k)
        }
        Ok(c)
    }

    pub fn endpoint(&self, url: Option<String>, id: Option<u64>) -> Option<String> {
        url.or_else(|| env::var("INTUS_RPC_URL").ok())
            .or_else(|| {
                id.and_then(|i| {
                    self.networks
                        .get(&i.to_string())
                        .or_else(|| self.networks.get(&network(i).to_lowercase()))
                        .cloned()
                })
            })
            .or_else(|| self.rpc_url.clone())
    }
}
