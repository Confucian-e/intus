use crate::{Result, fail, source};
use alloy::{
    dyn_abi::{DynSolValue as D, JsonAbiExt},
    json_abi::JsonAbi,
    primitives::hex,
};
use serde_json::{Value, json};
use std::path::PathBuf;

pub struct Decoder(Vec<JsonAbi>);

fn format_value(value: &D) -> Value {
    match value {
        D::Bool(v) => json!(v),
        D::Uint(v, _) => json!(v.to_string()),
        D::Int(v, _) => json!(v.to_string()),
        D::String(s) => json!(s),
        D::Bytes(b) => json!(hex::encode_prefixed(b)),
        D::FixedBytes(b, n) => json!(hex::encode_prefixed(&b[..*n])),
        D::Address(a) => json!(a),
        D::Function(f) => json!(f),
        D::Tuple(items) | D::Array(items) | D::FixedArray(items) => {
            Value::Array(items.iter().map(format_value).collect())
        }
    }
}

fn panic_reason(code: &str) -> &'static str {
    match code {
        "0" => "compiler panic",
        "1" => "assertion failed",
        "17" => "arithmetic overflow or underflow",
        "18" => "division or modulo by zero",
        "33" => "invalid enum conversion",
        "34" => "invalid storage byte array",
        "49" => "pop on empty array",
        "50" => "array index out of bounds",
        "65" => "memory allocation overflow",
        "81" => "uninitialized internal function",
        _ => "unknown panic code",
    }
}

#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct Decoded {
    pub signature: String,
    pub arguments: Vec<Value>,
    pub reason: Option<String>,
}

impl Decoder {
    pub fn load(paths: Vec<PathBuf>) -> Result<Self> {
        let mut list = vec![JsonAbi::parse([
            "error Error(string message)","error Panic(uint256 code)",
            "error ERC20InsufficientBalance(address sender,uint256 balance,uint256 needed)",
            "error ERC20InsufficientAllowance(address spender,uint256 allowance,uint256 needed)"
        ]).expect("built-in signatures")];
        for path in paths {
            let mut value = source::local(path)?;
            if let Some(abi) = value.get_mut("abi") {
                value = abi.take()
            }
            list.push(serde_json::from_value(value).map_err(|_| {
                fail(
                    "invalid_abi",
                    "Expected an ABI array or artifact containing abi.",
                    2,
                )
            })?)
        }
        Ok(Self(list))
    }

    pub fn function(&self, input: &[u8]) -> Option<String> {
        let selector = input.get(..4)?;
        let mut matches = self
            .0
            .iter()
            .flat_map(JsonAbi::functions)
            .filter(|f| f.selector().as_slice() == selector)
            .map(|f| f.signature());
        let first = matches.next()?;
        matches.all(|s| s == first).then_some(first)
    }

    pub fn error(&self, data: &[u8]) -> Option<Decoded> {
        let selector = data.get(..4)?;
        let mut found: Option<Decoded> = None;
        for e in self
            .0
            .iter()
            .flat_map(JsonAbi::errors)
            .filter(|e| e.selector().as_slice() == selector)
        {
            let Ok(args) = e.abi_decode_input(&data[4..]) else {
                continue;
            };
            // Reject noncanonical encodings and ambiguous selector matches.
            if e.abi_encode_input_raw(&args).ok()?.as_slice() != &data[4..] {
                continue;
            }
            let signature = e.signature();
            if let Some(prev) = &found
                && prev.signature != signature
            {
                return None;
            }
            let arguments: Vec<_> = args.iter().map(format_value).collect();
            let reason = match signature.as_str() {
                "Error(string)" => Some(arguments[0].as_str()?.to_owned()),
                "Panic(uint256)" => Some(panic_reason(arguments[0].as_str()?).into()),
                "ERC20InsufficientAllowance(address,uint256,uint256)" => Some(format!(
                    "Insufficient allowance for {} (available {}, required {}, raw units)",
                    arguments[0].as_str()?,
                    arguments[1].as_str()?,
                    arguments[2].as_str()?
                )),
                "ERC20InsufficientBalance(address,uint256,uint256)" => Some(format!(
                    "Insufficient balance for {} (available {}, required {}, raw units)",
                    arguments[0].as_str()?,
                    arguments[1].as_str()?,
                    arguments[2].as_str()?
                )),
                _ => None,
            };
            found = Some(Decoded {
                signature,
                arguments,
                reason,
            });
        }
        found
    }
}
