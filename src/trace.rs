use crate::{
    decode::{Argument, Decoded, Decoder},
    enrich::Metadata,
};
use alloy::primitives::{Address, Bytes, TxHash, U256, hex};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Frame {
    #[serde(skip)]
    pub(crate) token: Option<crate::token::Token>,
    #[serde(skip)]
    pub(crate) historical: Option<crate::proxy::Target>,
    #[serde(rename = "type")]
    pub(crate) op: String,
    from: Address,
    pub(crate) to: Option<Address>,
    pub(crate) input: Bytes,
    gas_used: Option<U256>,
    error: Option<String>,
    revert_reason: Option<String>,
    pub(crate) output: Option<Bytes>,
    #[serde(default)]
    pub(crate) calls: Vec<Frame>,
}

#[derive(Serialize, JsonSchema)]
pub struct Report {
    #[serde(skip)]
    pub verbose: bool,
    gas_used: Option<String>,
    tx_hash: Option<String>,
    status: Status,
    enrichment: Metadata,
    frame_count: usize,
    failed_count: usize,
    diagnosis: Option<Diagnosis>,
    frames: Option<Vec<Row>>,
}
#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Status {
    Success,
    Reverted,
    Failed,
}
#[derive(Serialize, JsonSchema)]
struct Diagnosis {
    #[serde(skip_serializing_if = "Option::is_none")]
    amounts: Option<crate::token::Amounts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    location: Option<crate::sourcemap::Location>,
    candidate_path: String,
    evidence: Evidence,
    frame: Row,
}
#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Evidence {
    TopLevel,
    MatchingRevertData,
    AmbiguousChildren,
    UnmatchedChildFailure,
}

#[derive(Serialize, JsonSchema)]
struct Row {
    #[serde(skip_serializing_if = "Option::is_none")]
    transfer_amount: Option<crate::token::Transfer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    token: Option<crate::token::Token>,
    path: String,
    op: String,
    from: String,
    to: Option<String>,
    gas_used: Option<String>,
    selector: Option<String>,
    contract: Option<String>,
    function: Option<String>,
    arguments: Option<Vec<Argument>>,
    /// Undecoded calldata, omitted in compact summaries.
    #[serde(skip_serializing_if = "Option::is_none")]
    raw_input: Option<String>,
    /// Successful return data without a verified decoding.
    #[serde(skip_serializing_if = "Option::is_none")]
    raw_output: Option<String>,
    returns: Option<Vec<Argument>>,
    implementation: Option<String>,
    implementation_evidence: Option<String>,
    error: Option<String>,
    revert_reason: Option<String>,
    revert_data: Option<String>,
    decoded: Option<Decoded>,
}
impl Frame {
    pub(crate) fn failed(&self) -> bool {
        self.error.as_ref().is_some_and(|s| !s.is_empty()) || self.revert_reason.is_some()
    }
    fn row(&self, path: String, decoder: &Decoder, compact: bool) -> Row {
        let data = self.output.as_deref().filter(|_| self.failed());
        let input = if self.op.starts_with("CREATE") {
            &[][..]
        } else {
            &self.input[..]
        };
        let targets = self.abi_targets();
        let call = decoder.function(
            &targets,
            input,
            self.output
                .as_ref()
                .map(|v| v.as_ref())
                .filter(|_| !self.failed()),
        );
        let (function, arguments, returns) = call
            .map(|c| (Some(c.signature), c.arguments, c.returns))
            .unwrap_or_default();
        let implementation = self.implementation();
        Row {
            transfer_amount: self
                .token
                .as_ref()
                .and_then(|t| crate::token::transfer(t, input)),
            token: self.token.clone(),
            path,
            op: self.op.clone(),
            from: self.from.to_string(),
            to: self.to.map(|a| a.to_string()),
            gas_used: self.gas_used.map(|g| g.to_string()),
            selector: input.get(..4).map(hex::encode_prefixed),
            contract: targets.iter().find_map(|a| decoder.names.get(a).cloned()),
            function,
            raw_input: (!compact && arguments.is_none() && !input.is_empty())
                .then(|| hex::encode_prefixed(input)),
            raw_output: self
                .output
                .as_ref()
                .filter(|b| {
                    !compact
                        && !self.failed()
                        && returns.is_none()
                        && !b.is_empty()
                        && !self.op.starts_with("CREATE")
                })
                .map(hex::encode_prefixed),
            arguments,
            returns,
            implementation: implementation.map(|t| t.address.to_string()),
            implementation_evidence: implementation.map(|t| t.evidence.to_owned()),
            error: self.error.clone(),
            revert_reason: self.revert_reason.clone(),
            revert_data: data.map(hex::encode_prefixed),
            decoded: data.and_then(|d| decoder.error(&targets, d)),
        }
    }

    fn visit(&self, path: String, decoder: &Decoder, report: &mut Report) {
        report.frame_count += 1;
        report.failed_count += usize::from(self.failed());
        if let Some(rows) = &mut report.frames {
            rows.push(self.row(path.clone(), decoder, false))
        }
        for (i, child) in self.calls.iter().enumerate() {
            child.visit(format!("{path}.{i}"), decoder, report)
        }
    }

    fn diagnose(
        &self,
        decoder: &Decoder,
        mut mapper: Option<crate::sourcemap::Mapper>,
        meta: &mut Metadata,
    ) -> Diagnosis {
        let mut current = self;
        let mut path = "0".to_string();
        let evidence = loop {
            let mut matches = current.calls.iter().enumerate().filter(|(_, child)| {
                child.failed()
                    && current.output.as_ref().is_some_and(|b| !b.is_empty())
                    && child.output == current.output
            });
            match (matches.next(), matches.next()) {
                (Some((index, child)), None) => {
                    path.push_str(&format!(".{index}"));
                    current = child;
                }
                (Some(_), Some(_)) => break Evidence::AmbiguousChildren,
                _ if current.calls.iter().any(Frame::failed) => {
                    break Evidence::UnmatchedChildFailure;
                }
                _ if path == "0" => break Evidence::TopLevel,
                _ => break Evidence::MatchingRevertData,
            }
        };
        let location = mapper
            .as_mut()
            .and_then(|m| match m.locate(self, current, &path, meta) {
                Ok(location) => Some(location),
                Err(code) => {
                    meta.warn(code, current.to);
                    None
                }
            });
        let frame = current.row(path.clone(), decoder, true);
        Diagnosis {
            amounts: crate::token::amounts(frame.decoded.as_ref(), frame.token.as_ref()),
            location,
            candidate_path: path.clone(),
            evidence,
            frame,
        }
    }
}

pub fn analyze(
    frame: Frame,
    hash: Option<TxHash>,
    decoder: &Decoder,
    summary: bool,
    mut enrichment: Metadata,
    mapper: Option<crate::sourcemap::Mapper>,
) -> Report {
    let status = if !frame.failed() {
        Status::Success
    } else if frame.revert_reason.is_some()
        || frame
            .error
            .as_ref()
            .is_some_and(|e| e.to_lowercase().contains("revert"))
    {
        Status::Reverted
    } else {
        Status::Failed
    };
    let diagnosis = frame
        .failed()
        .then(|| frame.diagnose(decoder, mapper, &mut enrichment));
    let mut report = Report {
        verbose: false,
        gas_used: frame.gas_used.map(|g| g.to_string()),
        tx_hash: hash.map(|h| h.to_string()),
        status,
        enrichment,
        frame_count: 0,
        failed_count: 0,
        diagnosis,
        frames: (!summary).then(Vec::new),
    };
    frame.visit("0".into(), decoder, &mut report);
    report
}

mod render;
