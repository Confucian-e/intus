use crate::{Result, fail, source};
use alloy::{
    dyn_abi::{DynSolValue as D, FunctionExt, JsonAbiExt},
    json_abi::{JsonAbi, Param},
    primitives::{Address, hex},
};
use serde_json::{Value, json};
use std::path::PathBuf;

pub struct Decoder {
    pub names: std::collections::HashMap<Address, String>,
    local: Vec<JsonAbi>,
    pub remote: std::collections::HashMap<Address, JsonAbi>,
}

#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct Argument {
    pub name: String,
    #[serde(rename = "type")]
    ty: String,
    pub value: Value,
}

fn params(names: &[Param], values: &[D]) -> Vec<Argument> {
    names
        .iter()
        .zip(values)
        .map(|(p, v)| Argument {
            name: p.name.clone(),
            ty: p.selector_type().into_owned(),
            value: format_value(v),
        })
        .collect()
}

pub struct Call {
    pub signature: String,
    pub arguments: Option<Vec<Argument>>,
    pub returns: Option<Vec<Argument>>,
}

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
        Ok(Self {
            local: list,
            remote: Default::default(),
            names: Default::default(),
        })
    }

    fn abis(&self, targets: &[Address]) -> impl Iterator<Item = &JsonAbi> {
        targets
            .iter()
            .filter_map(|a| self.remote.get(a))
            .chain(self.local.iter())
    }

    pub fn function(
        &self,
        targets: &[Address],
        input: &[u8],
        output: Option<&[u8]>,
    ) -> Option<Call> {
        let selector = input.get(..4)?;
        let mut matches = self
            .abis(targets)
            .flat_map(JsonAbi::functions)
            .filter(|f| f.selector().as_slice() == selector);
        let f = matches.next()?;
        let signature = f.signature();
        let mut unique_outputs = true;
        for other in matches {
            if other.signature() != signature {
                return None;
            }
            if !other
                .outputs
                .iter()
                .map(Param::selector_type)
                .eq(f.outputs.iter().map(Param::selector_type))
            {
                unique_outputs = false
            }
        }
        let arguments = f
            .abi_decode_input(&input[4..])
            .ok()
            .filter(|a| f.abi_encode_input_raw(a).ok().as_deref() == Some(&input[4..]))
            .map(|a| params(&f.inputs, &a));
        let returns = output
            .filter(|_| unique_outputs && arguments.is_some())
            .and_then(|data| {
                let values = f.abi_decode_output(data).ok()?;
                (f.abi_encode_output(&values).ok()?.as_slice() == data)
                    .then(|| params(&f.outputs, &values))
            });
        Some(Call {
            signature,
            arguments,
            returns,
        })
    }

    pub fn error(&self, targets: &[Address], data: &[u8]) -> Option<Decoded> {
        let selector = data.get(..4)?;
        let mut found: Option<Decoded> = None;
        for e in self
            .abis(targets)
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
                "ReturnAmountIsNotEnough()" => {
                    Some("Swap output was below the minimum required amount.".into())
                }
                "OwnableUnauthorizedAccount(address)" => Some(format!(
                    "Caller {} is not the contract owner.",
                    arguments[0].as_str()?
                )),
                "EnforcedPause()" => Some("The contract is paused.".into()),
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

#[cfg(test)]
mod tests {
    use super::*;
    use alloy::primitives::U256;
    #[test]
    fn dynamic_arrays_and_multiple_returns() {
        let abi = JsonAbi::parse([
            "function quote(uint256[] amounts,string memo) returns (bytes result,bool ok)",
        ])
        .unwrap();
        let f = abi.functions().next().unwrap();
        let input = f
            .abi_encode_input(&[
                D::Array(vec![D::Uint(U256::MAX, 256)]),
                D::String("hello".into()),
            ])
            .unwrap();
        let output = f
            .abi_encode_output(&[D::Bytes(vec![0xab]), D::Bool(true)])
            .unwrap();
        let decoder = Decoder {
            local: vec![abi],
            remote: Default::default(),
            names: Default::default(),
        };
        let call = decoder.function(&[], &input, Some(&output)).unwrap();
        let args = call.arguments.unwrap();
        assert_eq!(args[0].value, json!([U256::MAX.to_string()]));
        assert_eq!(args[1].value, "hello");
        let returns = call.returns.unwrap();
        assert_eq!(returns[0].value, "0xab");
        assert_eq!(returns[1].value, true);
    }
    #[test]
    fn conflicting_output_types_do_not_produce_a_value() {
        let local = [
            "function query() returns (bool)",
            "function query() returns (uint256)",
        ]
        .map(|s| JsonAbi::parse([s]).unwrap());
        let input = local[0].functions().next().unwrap().selector();
        let decoder = Decoder {
            local: local.into(),
            remote: Default::default(),
            names: Default::default(),
        };
        assert!(
            decoder
                .function(&[], input.as_slice(), Some(&[0; 32]))
                .unwrap()
                .returns
                .is_none()
        );
    }
}
