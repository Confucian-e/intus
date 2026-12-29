//! Optional read-only historical ERC-20 metadata. Amounts never pass through floats.
use crate::{
    cache::Cache, config::Config, decode::Decoded, enrich::Metadata, source, trace::Frame,
};
use alloy::primitives::{Address, Bytes, TxHash, U64, U256};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashMap, time::Instant};

#[derive(Serialize, Deserialize, Clone, JsonSchema)]
pub struct Token {
    pub address: String,
    pub symbol: String,
    pub decimals: u8,
}

#[derive(Serialize, JsonSchema)]
pub struct Amounts {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_id: Option<String>,
    pub role: String,
    pub account: String,
    pub available: String,
    pub required: String,
    pub shortfall: Option<String>,
    pub formatted: Option<DisplayAmounts>,
}
#[derive(Serialize, JsonSchema)]
pub struct DisplayAmounts {
    pub available: String,
    pub required: String,
    pub shortfall: Option<String>,
}

#[derive(Serialize, JsonSchema)]
pub struct Transfer {
    pub raw: String,
    pub formatted: String,
}
pub fn transfer(token: &Token, input: &[u8]) -> Option<Transfer> {
    let (addresses, last) = input.get(4..)?.split_last_chunk::<32>()?;
    if !addresses
        .as_chunks::<32>()
        .0
        .iter()
        .all(|word| word[..12] == [0; 12])
    {
        return None;
    }
    let raw = U256::from_be_slice(last).to_string();
    Some(Transfer {
        formatted: format_amount(&raw, token.decimals),
        raw,
    })
}

pub fn format_amount(raw: &str, decimals: u8) -> String {
    let places = usize::from(decimals);
    if places == 0 {
        return raw.to_owned();
    }
    let digits = format!("{raw:0>width$}", width = places + 1);
    let (whole, fraction) = digits.split_at(digits.len() - places);
    let fraction = fraction.trim_end_matches('0');
    if fraction.is_empty() {
        whole.into()
    } else {
        format!("{whole}.{fraction}")
    }
}

pub fn shortfall(available: &str, required: &str) -> Option<String> {
    required
        .parse::<U256>()
        .ok()?
        .checked_sub(available.parse().ok()?)
        .map(|v| v.to_string())
}

pub fn amounts(error: Option<&Decoded>, token: Option<&Token>) -> Option<Amounts> {
    let error = error?;
    let (role, token_id) = match error.signature.as_str() {
        "ERC20InsufficientBalance(address,uint256,uint256)" => ("sender", None),
        "ERC20InsufficientAllowance(address,uint256,uint256)" => ("spender", None),
        "ERC1155InsufficientBalance(address,uint256,uint256,uint256)" => {
            ("sender", Some(error.arguments[3].as_str()?.to_owned()))
        }
        _ => return None,
    };
    let account = error.arguments[0].as_str()?.to_owned();
    let available = error.arguments[1].as_str()?.to_owned();
    let required = error.arguments[2].as_str()?.to_owned();
    let shortfall = shortfall(&available, &required);
    let formatted = token
        .filter(|_| token_id.is_none())
        .map(|t| DisplayAmounts {
            available: format_amount(&available, t.decimals),
            required: format_amount(&required, t.decimals),
            shortfall: shortfall.as_ref().map(|s| format_amount(s, t.decimals)),
        });
    Some(Amounts {
        token_id,
        role: role.into(),
        account,
        available,
        required,
        shortfall,
        formatted,
    })
}

fn rpc(url: &Option<String>, method: &str, params: Value) -> Option<Value> {
    let mut v = source::request(url.clone(), method, params).ok()?;
    v.get_mut("result").map(Value::take)
}
fn symbol(data: &[u8]) -> Option<String> {
    let bytes = match data.len() {
        32 => {
            let n = data.iter().position(|b| *b == 0).unwrap_or(32);
            if data[n..].iter().any(|b| *b != 0) {
                return None;
            }
            &data[..n]
        }
        96 if U256::from_be_slice(&data[..32]) == U256::from(32) => {
            let len = U256::from_be_slice(&data[32..64]).try_into().ok()?;
            let bytes = data[64..].get(..len)?;
            if data[64 + len..].iter().any(|b| *b != 0) {
                return None;
            }
            bytes
        }
        _ => return None,
    };
    let s = std::str::from_utf8(bytes).ok()?;
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic())).then(|| s.to_owned())
}
fn fetch(url: &Option<String>, block: &str, address: Address) -> Option<Token> {
    let call = |data: &str| -> Option<Bytes> {
        serde_json::from_value(rpc(
            url,
            "eth_call",
            json!([{"to":address,"data":data},block]),
        )?)
        .ok()
    };
    let decimals = call("0x313ce567")?;
    if decimals.len() != 32 || decimals[..31] != [0; 31] {
        return None;
    }
    let symbol = symbol(&call("0x95d89b41")?)?;
    Some(Token {
        address: address.to_string(),
        symbol,
        decimals: decimals[31],
    })
}

fn collect<'a>(
    f: &'a mut Frame,
    context: Option<Address>,
    all: bool,
    out: &mut Vec<(Address, &'a mut Option<Token>)>,
) {
    let address = match f.op.as_str() {
        "CALL" | "STATICCALL" => f.to,
        "DELEGATECALL" | "CALLCODE" => context,
        _ => None,
    };
    let transfer = matches!(
        (f.input.get(..4), f.input.len()),
        (Some([0xa9, 0x05, 0x9c, 0xbb]), 68) | (Some([0x23, 0xb8, 0x72, 0xdd]), 100)
    );
    let insufficient = f.failed()
        && f.output.as_ref().is_some_and(|b| {
            b.len() == 100
                && matches!(
                    b.get(..4),
                    Some([0xfb, 0x8f, 0x41, 0xb2] | [0xe4, 0x50, 0xd3, 0x8c])
                )
        });
    // Suppress attribution on a router that only forwarded another token's error.
    let bubbled = f.failed()
        && f.calls
            .iter()
            .any(|c| c.failed() && c.output == f.output && c.op != "DELEGATECALL");
    if let Some(a) = address
        && transfer
        && (all || insufficient)
        && !bubbled
    {
        out.push((a, &mut f.token))
    }
    for child in &mut f.calls {
        collect(child, address, all, out)
    }
}

pub fn enrich(
    root: &mut Frame,
    hash: TxHash,
    url: &Option<String>,
    cfg: &Config,
    all: bool,
    meta: &mut Metadata,
) {
    let mut targets = Vec::new();
    collect(root, None, all, &mut targets);
    if targets.is_empty() {
        return;
    }
    if meta.block_number.is_none() {
        let block = rpc(url, "eth_getTransactionReceipt", json!([hash]))
            .and_then(|r| serde_json::from_value::<U64>(r["blockNumber"].clone()).ok());
        meta.block_number = block.map(|v| format!("{v:#x}"));
    }
    let Some(block) = meta.block_number.clone() else {
        meta.warn("token_block_unavailable", None);
        return;
    };
    let disk = meta
        .chain_id
        .as_ref()
        .and_then(|s| s.parse().ok())
        .map(|chain| {
            Cache::new(
                cfg,
                chain,
                &format!("token:{block}:{}", url.as_deref().unwrap_or_default()),
            )
        });
    let mut seen = HashMap::<Address, Option<Token>>::new();
    let start = Instant::now();
    let mut limited = false;
    for (addr, slot) in targets {
        if !seen.contains_key(&addr) && (seen.len() >= 8 || start.elapsed().as_secs() >= 12) {
            if !limited {
                meta.warn("token_budget_exhausted", None);
                limited = true
            }
            continue;
        }
        *slot = seen
            .entry(addr)
            .or_insert_with(|| {
                if let Some(t) = disk
                    .as_ref()
                    .and_then(|d| d.read::<Token>(addr))
                    .filter(|t| t.address == addr.to_string())
                {
                    return Some(t);
                }
                let Some(t) = fetch(url, &block, addr) else {
                    meta.warn("token_metadata_unavailable", Some(addr));
                    return None;
                };
                if let Some(cache) = &disk
                    && cache.save(addr, &t).is_err()
                {
                    meta.warn("cache_write_failed", Some(addr))
                }
                Some(t)
            })
            .clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decimal_scaling() {
        assert_eq!(format_amount("500000000", 6), "500");
        assert_eq!(format_amount("1", 18), "0.000000000000000001");
        assert_eq!(format_amount("100050", 4), "10.005");
        assert_eq!(
            format_amount(&U256::MAX.to_string(), 0),
            U256::MAX.to_string()
        );
    }
    #[test]
    fn symbol_forms() {
        let mut b = [0; 96];
        b[31] = 32;
        b[63] = 3;
        b[64..67].copy_from_slice(b"ABC");
        assert_eq!(symbol(&b).unwrap(), "ABC");
        assert_eq!(symbol(&b[64..]).unwrap(), "ABC");
        b[64] = 27;
        assert!(symbol(&b).is_none());
        b[63] = 255;
        assert!(symbol(&b).is_none());
    }
}
