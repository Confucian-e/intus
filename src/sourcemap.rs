//! Map one diagnosed frame to solc's byte-based source range.
use crate::{Result, enrich::Metadata, fail, source, trace::Frame};
use alloy::primitives::{Bytes, TxHash, U64, hex};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(clap::Args)]
pub struct SourceOptions {
    /// Map a failed frame using a Foundry or Hardhat solc build-info JSON file
    #[arg(long)]
    build_info: Option<PathBuf>,
    /// Saved debug_traceTransaction structLogs (with --file)
    #[arg(long,requires_all=["file","build_info"])]
    opcodes: Option<PathBuf>,
    /// Saved eth_getCode result for the candidate code address (with --file)
    #[arg(long,requires_all=["file","build_info"])]
    runtime_code: Option<PathBuf>,
}

#[derive(Serialize, JsonSchema)]
pub struct Location {
    #[serde(skip)]
    pub context: Vec<(usize, String)>,
    pub contract: String,
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
    byte_offset: usize,
    byte_length: usize,
    pub pc: usize,
    pub opcode: String,
    instruction_index: usize,
    pub snippet: String,
    code_match: String,
    code_source: String,
}

#[derive(Deserialize)]
struct Step {
    depth: usize,
    pc: usize,
    op: String,
}

type Mapping<T> = std::result::Result<T, &'static str>;

fn logs(mut data: Value) -> serde_json::Result<Vec<Step>> {
    serde_json::from_value(
        data.get_mut("structLogs")
            .map(Value::take)
            .unwrap_or_default(),
    )
}

fn unwrap_value(mut v: Value) -> Value {
    if let Some(r) = v.get_mut("result") {
        r.take()
    } else {
        v
    }
}

fn rpc(url: &Option<String>, method: &str, params: Value) -> Option<Value> {
    let mut v = source::request(url.clone(), method, params).ok()?;
    v.get_mut("result").map(Value::take)
}

pub struct Mapper {
    build: Value,
    steps: Option<Vec<Step>>,
    code: Option<Bytes>,
    live: Option<(TxHash, Option<String>)>,
}
impl SourceOptions {
    pub fn load(self, hash: Option<TxHash>, url: Option<String>) -> Result<Option<Mapper>> {
        let Some(path) = self.build_info else {
            return Ok(None);
        };
        let build = source::local(path)?;
        if !build["input"]["sources"].is_object()
            || !build["output"]["contracts"].is_object()
            || !build["output"]["sources"].is_object()
        {
            return Err(fail(
                "invalid_build_info",
                "Expected solc build-info with input.sources and output.contracts/sources.",
                2,
            ));
        }
        let steps = if let Some(path) = self.opcodes {
            Some(logs(unwrap_value(source::local(path)?)).map_err(|_| {
                fail(
                    "invalid_opcodes",
                    "Expected structLogs with depth, pc and op.",
                    2,
                )
            })?)
        } else if hash.is_none() {
            return Err(fail(
                "missing_opcodes",
                "Add --opcodes for a saved call tree.",
                2,
            ));
        } else {
            None
        };
        let code = self
            .runtime_code
            .map(|path| {
                serde_json::from_value(unwrap_value(source::local(path)?)).map_err(|_| {
                    fail(
                        "invalid_runtime_code",
                        "Expected a hex JSON string or eth_getCode envelope.",
                        2,
                    )
                })
            })
            .transpose()?;
        Ok(Some(Mapper {
            build,
            steps,
            code,
            live: hash.map(|h| (h, url)),
        }))
    }
}

// Keep only the execution slice belonging to each selected child. CALLs to
// empty code or precompiles may occupy a callTracer slot without deeper logs.
fn terminal<'a>(mut steps: &'a [Step], mut frame: &Frame, path: &str) -> Mapping<&'a Step> {
    let mismatch = "opcode_path_mismatch";
    let mut depth = steps.first().ok_or(mismatch)?.depth;
    if depth > 1
        || steps.iter().any(|s| s.depth < depth)
        || steps
            .windows(2)
            .any(|w| w[1].depth > w[0].depth.saturating_add(1))
    {
        return Err(mismatch);
    }
    for index in path.split('.').skip(1) {
        let index = index.parse::<usize>().map_err(|_| mismatch)?;
        let mut children = frame
            .calls
            .iter()
            .enumerate()
            .filter(|(_, c)| c.op != "SELFDESTRUCT");
        let mut selected = None;
        for (i, s) in steps.iter().enumerate().filter(|(_, s)| s.depth == depth) {
            if !matches!(
                s.op.as_str(),
                "CALL" | "CALLCODE" | "STATICCALL" | "DELEGATECALL" | "CREATE" | "CREATE2"
            ) {
                continue;
            }
            let (n, child) = children.next().ok_or(mismatch)?;
            if child.op != s.op {
                return Err(mismatch);
            }
            if n == index {
                selected = Some((i + 1, child))
            }
        }
        if children.next().is_some() {
            return Err(mismatch);
        }
        let (start, child) = selected.ok_or(mismatch)?;
        let tail = &steps[start..];
        let len = tail.iter().take_while(|s| s.depth > depth).count();
        steps = &tail[..len];
        depth += 1;
        if steps.first().is_none_or(|s| s.depth != depth) {
            return Err(mismatch);
        }
        frame = child;
    }
    let last = steps.last().filter(|s| s.depth == depth).ok_or(mismatch)?;
    if !matches!(last.op.as_str(), "REVERT" | "INVALID") {
        return Err("unsupported_terminal_opcode");
    }
    Ok(last)
}

impl Mapper {
    pub fn locate(
        &mut self,
        root: &Frame,
        target: &Frame,
        path: &str,
        meta: &mut Metadata,
    ) -> Mapping<Location> {
        if let Some((hash, url)) = &self.live {
            let opts = json!({
                "disableStorage":true, "disableStack":true,
                "enableMemory":false, "enableReturnData":false
            });
            let data = rpc(url, "debug_traceTransaction", json!([hash, opts]))
                .ok_or("opcode_trace_unavailable")?;
            self.steps = Some(logs(data).map_err(|_| "invalid_opcodes")?);
        }
        let step = terminal(self.steps.as_deref().ok_or("invalid_opcodes")?, root, path)?;
        let creation = matches!(target.op.as_str(), "CREATE" | "CREATE2");
        let (code, origin) = if creation {
            (&target.input, "initcode")
        } else if let Some((hash, url)) = &self.live {
            let addr = target.to.ok_or("missing_code_address")?;
            if meta.block_number.is_none() {
                let receipt = rpc(url, "eth_getTransactionReceipt", json!([hash]))
                    .ok_or("source_block_unavailable")?;
                let block: U64 = serde_json::from_value(receipt["blockNumber"].clone())
                    .map_err(|_| "source_block_unavailable")?;
                meta.block_number = Some(format!("{block:#x}"));
            }
            let data = rpc(url, "eth_getCode", json!([addr, meta.block_number]))
                .ok_or("runtime_code_unavailable")?;
            self.code = serde_json::from_value(data).ok();
            (
                self.code.as_ref().ok_or("runtime_code_unavailable")?,
                "block_end",
            )
        } else {
            (self.code.as_ref().ok_or("missing_runtime_code")?, "file")
        };
        map(&self.build, code, step, creation, origin)
    }
}

fn match_code(object: &Value, code: &[u8], creation: bool) -> Option<&'static str> {
    let s = object["object"].as_str()?;
    let s = s.strip_prefix("0x").unwrap_or(s);
    if s.is_empty() || s.len() % 2 != 0 || !s.is_ascii() {
        return None;
    }
    let len = s.len() / 2;
    if (!creation && code.len() != len) || len > code.len() {
        return None;
    }
    let mut expected = s.as_bytes().to_vec();
    let mut masked = false;
    // Ignore only compiler-declared fixed ranges, never an arbitrary metadata suffix.
    let mut mask = |refs: &Value| -> Option<()> {
        for r in refs.as_array()? {
            let start = usize::try_from(r["start"].as_u64()?).ok()?;
            let size = usize::try_from(r["length"].as_u64()?).ok()?;
            let end = start.checked_add(size)?;
            if size == 0 || size > 32 || end > len {
                return None;
            }
            hex::encode_to_slice(&code[start..end], &mut expected[start * 2..end * 2]).ok()?;
            masked = true;
        }
        Some(())
    };
    if let Some(refs) = object["immutableReferences"].as_object() {
        for r in refs.values() {
            mask(r)?
        }
    }
    if let Some(files) = object["linkReferences"].as_object() {
        for file in files.values() {
            for r in file.as_object()?.values() {
                mask(r)?
            }
        }
    }
    if hex::decode(expected).ok()? != code[..len] {
        return None;
    }
    Some(if masked {
        "compiler_references"
    } else {
        "exact"
    })
}

fn instruction(code: &[u8], step: &Step) -> Mapping<usize> {
    let mut pc = 0;
    let mut index = 0;
    while pc < step.pc {
        let op = *code.get(pc).ok_or("invalid_pc")?;
        pc += 1 + if (0x60..=0x7f).contains(&op) {
            usize::from(op - 0x5f)
        } else {
            0
        };
        index += 1;
    }
    if pc != step.pc {
        return Err("invalid_pc");
    }
    match (code.get(pc), step.op.as_str()) {
        (Some(0xfd), "REVERT") | (Some(0xfe), "INVALID") => Ok(index),
        _ => Err("opcode_mismatch"),
    }
}

fn span(map: &str, index: usize) -> Mapping<[usize; 3]> {
    let mut fields = [-1i64; 3];
    for (i, entry) in map.split(';').enumerate() {
        for (field, value) in fields.iter_mut().zip(entry.split(':')) {
            if !value.is_empty() {
                *field = value.parse().map_err(|_| "invalid_source_map")?
            }
        }
        if i == index {
            if fields[2] < 0 {
                return Err("unmapped_instruction");
            }
            if fields[0] < 0 || fields[1] <= 0 {
                return Err("invalid_source_span");
            }
            return Ok(fields.map(|v| v as usize));
        }
    }
    Err("unmapped_instruction")
}

fn position(prefix: &str) -> (usize, usize) {
    (
        1 + prefix.bytes().filter(|b| *b == b'\n').count(),
        1 + prefix.rsplit('\n').next().unwrap_or("").chars().count(),
    )
}

fn map(build: &Value, code: &[u8], step: &Step, creation: bool, origin: &str) -> Mapping<Location> {
    let output = &build["output"];
    let key = if creation {
        "bytecode"
    } else {
        "deployedBytecode"
    };
    let mut found = None;
    for (file, contracts) in output["contracts"]
        .as_object()
        .ok_or("invalid_build_info")?
    {
        for (name, contract) in contracts.as_object().ok_or("invalid_build_info")? {
            let object = &contract["evm"][key];
            if let Some(kind) = match_code(object, code, creation) {
                if found.is_some() {
                    return Err("ambiguous_bytecode");
                }
                found = Some((format!("{file}:{name}"), object, kind));
            }
        }
    }
    let (contract, object, kind) = found.ok_or("bytecode_mismatch")?;
    let instruction_index = instruction(code, step)?;
    let [offset, length, id] = span(
        object["sourceMap"].as_str().ok_or("missing_source_map")?,
        instruction_index,
    )?;
    let mut sources = output["sources"]
        .as_object()
        .ok_or("invalid_build_info")?
        .iter()
        .filter(|(_, v)| v["id"].as_u64() == Some(id as u64));
    let (file, _) = sources.next().ok_or("generated_or_unknown_source")?;
    if sources.next().is_some() {
        return Err("ambiguous_source_id");
    }
    let text = build["input"]["sources"][file]["content"]
        .as_str()
        .ok_or("missing_source_content")?;
    let end = offset.checked_add(length).ok_or("invalid_source_span")?;
    let slice = text.get(offset..end).ok_or("invalid_source_span")?;
    let (line, column) = position(&text[..offset]);
    let (end_line, end_column) = position(&text[..end]);
    let context = text
        .lines()
        .enumerate()
        .skip(line.saturating_sub(3))
        .take_while(|(i, _)| *i < line + 2)
        .map(|(i, s)| (i + 1, s.to_owned()))
        .collect();
    Ok(Location {
        context,
        contract,
        file: file.clone(),
        line,
        column,
        end_line,
        end_column,
        byte_offset: offset,
        byte_length: length,
        pc: step.pc,
        opcode: step.op.clone(),
        instruction_index,
        snippet: slice.chars().take(240).collect(),
        code_match: kind.into(),
        code_source: origin.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(pc: usize) -> Step {
        Step {
            pc,
            depth: 1,
            op: "REVERT".into(),
        }
    }

    #[test]
    fn skip_push_immediates_and_count_push_zero() {
        let code = [0x5f, 0x61, 0xfd, 0xfd, 0xfd];
        assert_eq!(instruction(&code, &step(4)), Ok(2));
        assert_eq!(instruction(&code, &step(3)), Err("invalid_pc"));
        assert_eq!(instruction(&code, &step(1)), Err("opcode_mismatch"));
    }

    #[test]
    fn inherited_entries_and_generated_sources() {
        let s = "4:9:2:-:0;:3;:::i;;5::7;::-1";
        assert_eq!(span(s, 3), Ok([4, 3, 2]));
        assert_eq!(span(s, 4), Ok([5, 3, 7]));
        assert_eq!(span(s, 5), Err("unmapped_instruction"));
        assert_eq!(span(s, 6), Err("unmapped_instruction"));
        assert_eq!(span("a:1:0", 0), Err("invalid_source_map"));
    }

    #[test]
    fn unicode_in_import_and_creation_arguments() {
        let build = json!({"input":{"sources":{"Library.sol":{"content":"x\n水💧revert();"}}},
        "output":{"sources":{"Library.sol":{"id":2}},"contracts":{"Main.sol":{"Main":{"evm":{
            "bytecode":{"object":"60fffd","sourceMap":"0:1:0;9:8:2"}
        }}}}}});
        let loc = map(
            &build,
            &[0x60, 0xff, 0xfd, 0xff],
            &step(2),
            true,
            "initcode",
        )
        .ok()
        .unwrap();
        assert_eq!((loc.line, loc.column, loc.end_column), (2, 3, 11));
        assert_eq!(loc.snippet, "revert()");
        assert_eq!(loc.file, "Library.sol");
    }

    #[test]
    fn only_declared_reference_ranges_may_differ() {
        let obj = json!({"object":"610000fd","immutableReferences":{"3":[{"start":1,"length":2}]}});
        assert_eq!(
            match_code(&obj, &[0x61, 1, 2, 0xfd], false),
            Some("compiler_references")
        );
        assert_eq!(match_code(&obj, &[0x61, 1, 2, 0xff], false), None);
        assert_eq!(match_code(&obj, &[0x61, 1, 2, 0xfd, 0], false), None);
        let linked = json!({"object":"73__$0123456789012345678901234567890123$__fd","linkReferences":{"Lib":{"X":[{"start":1,"length":20}]}}});
        let mut code = vec![0x73; 21];
        code.push(0xfd);
        assert_eq!(
            match_code(&linked, &code, false),
            Some("compiler_references")
        );
    }
}
