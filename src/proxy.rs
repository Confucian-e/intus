use crate::{enrich::Metadata, source, trace::Frame};
use alloy::primitives::{Address, B256, Bytes, TxHash, U256, keccak256};
use serde_json::{Value, json};
use std::{collections::HashMap, time::Instant};

#[derive(Clone, Copy)]
pub struct Target {
    pub address: Address,
    pub evidence: &'static str,
}

impl Frame {
    // Forwarding is evidence about this frame, not proof of a permanent proxy.
    pub fn forwarded(&self) -> Option<&Frame> {
        if !matches!(self.op.as_str(), "CALL" | "STATICCALL" | "DELEGATECALL") {
            return None;
        }
        let mut children = self.calls.iter().filter(|c| c.op == "DELEGATECALL");
        let child = children.next()?;
        (children.next().is_none()
            && child.to.is_some()
            && child.to != self.to
            && child.input == self.input
            && child.output == self.output
            && child.failed() == self.failed())
        .then_some(child)
    }

    pub fn implementation(&self) -> Option<Target> {
        if let Some(child) = self.forwarded() {
            return Some(Target {
                address: child.to?,
                evidence: "forwarded_delegatecall",
            });
        }
        self.historical
    }

    pub fn targets(&self) -> Vec<Address> {
        fn collect(frame: &Frame, out: &mut Vec<Address>) {
            if !frame.op.starts_with("CREATE")
                && (frame.input.len() >= 4
                    || (frame.failed() && frame.output.as_ref().is_some_and(|v| v.len() >= 4)))
            {
                if let Some(target) = frame.implementation() {
                    out.push(target.address)
                }
                out.extend(frame.to);
            }
            for child in &frame.calls {
                collect(child, out)
            }
        }
        let mut result = Vec::new();
        collect(self, &mut result);
        result
    }

    pub fn abi_targets(&self) -> Vec<Address> {
        let mut frame = self;
        let mut addresses = Vec::new();
        loop {
            addresses.extend(frame.to);
            if let Some(child) = frame.forwarded() {
                frame = child
            } else {
                if let Some(t) = frame.historical {
                    addresses.push(t.address)
                }
                break;
            }
        }
        addresses.reverse();
        addresses
    }
}

fn rpc(url: &Option<String>, method: &str, args: Value) -> Option<Value> {
    let mut response = source::request(url.clone(), method, args).ok()?;
    response.get_mut("result").map(Value::take)
}
fn word(value: Value) -> Option<Address> {
    let b: B256 = serde_json::from_value(value).ok()?;
    (b[..12] == [0; 12]).then(|| Address::from_slice(&b[12..]))
}
fn lookup(url: &Option<String>, address: Address, block: &str) -> Option<Option<Target>> {
    let code: Bytes =
        serde_json::from_value(rpc(url, "eth_getCode", json!([address, block]))?).ok()?;
    if code.is_empty() {
        return Some(None);
    }
    if code.len() == 45
        && code.starts_with(&alloy::hex!("363d3d373d3d3d363d73"))
        && code.ends_with(&alloy::hex!("5af43d82803e903d91602b57fd5bf3"))
    {
        return Some(Some(Target {
            address: Address::from_slice(&code[10..30]),
            evidence: "erc1167_block_end",
        }));
    }
    let slot = |label: &str| {
        let key = U256::from_be_bytes(keccak256(label).0) - U256::ONE;
        word(rpc(
            url,
            "eth_getStorageAt",
            json!([address, format!("{key:#066x}"), block]),
        )?)
    };
    let implementation = slot("eip1967.proxy.implementation")?;
    if !implementation.is_zero() {
        return Some(Some(Target {
            address: implementation,
            evidence: "erc1967_block_end",
        }));
    }
    let beacon = slot("eip1967.proxy.beacon")?;
    if beacon.is_zero() {
        return Some(None);
    }
    let target = word(rpc(
        url,
        "eth_call",
        json!([{"to":beacon,"data":"0x5c60da1b"},block]),
    )?)?;
    Some((!target.is_zero()).then_some(Target {
        address: target,
        evidence: "beacon_block_end",
    }))
}

pub fn resolve(frame: &mut Frame, hash: TxHash, url: &Option<String>, meta: &mut Metadata) {
    let Some(block) = rpc(url, "eth_getTransactionReceipt", json!([hash])).and_then(|r| {
        serde_json::from_value::<alloy::primitives::U64>(r["blockNumber"].clone()).ok()
    }) else {
        meta.warn("proxy_block_unavailable", None);
        return;
    };
    let block = format!("{block:#x}");
    meta.block_number = Some(block.clone());
    let mut cache = HashMap::new();
    let mut pending = vec![frame];
    let start = Instant::now();
    while let Some(f) = pending.pop() {
        if matches!(f.op.as_str(), "CALL" | "STATICCALL")
            && let Some(address) = f.to
            && !f.calls.iter().any(|c| c.op == "DELEGATECALL")
        {
            if let Some(entry) = cache.get(&address) {
                f.historical = *entry
            } else {
                if cache.len() >= 8 || start.elapsed().as_secs() >= 20 {
                    meta.warn("proxy_budget_exhausted", None);
                    break;
                }
                let result = lookup(url, address, &block);
                if result.is_none() {
                    meta.warn("proxy_state_unavailable", Some(address))
                }
                f.historical = result
                    .flatten()
                    .filter(|t| t.address != address && !t.address.is_zero());
                cache.insert(address, f.historical);
            }
        }
        pending.extend(f.calls.iter_mut().rev());
    }
}
