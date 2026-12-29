mod propagation;
use crate::{
    decode::{Argument, Decoded, Decoder},
    diagnosis,
    enrich::Metadata,
};
use alloy::primitives::{Address, Bytes, TxHash, U256, hex};
use propagation::Hop;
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
    swap_output: Option<diagnosis::SwapOutput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    location: Option<crate::sourcemap::Location>,
    path: Vec<Hop>,
    explanation: diagnosis::Explanation,
    candidate_path: String,
    evidence: Evidence,
    frame: Row,
}
#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Evidence {
    TopLevel,
    MatchingRevertData,
    WrappedRevertData,
    AmbiguousChildren,
    UnmatchedChildFailure,
}

#[derive(Serialize, JsonSchema)]
struct Row {
    #[serde(skip_serializing_if = "Option::is_none")]
    failure_role: Option<FailureRole>,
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
#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum FailureRole {
    Candidate,
    Propagated,
    Handled,
    Uncertain,
}

impl Frame {
    pub(crate) fn failed(&self) -> bool {
        self.error.as_ref().is_some_and(|s| !s.is_empty()) || self.revert_reason.is_some()
    }
    fn call_input(&self) -> &[u8] {
        if self.op.starts_with("CREATE") {
            &[]
        } else {
            &self.input
        }
    }

    fn row(
        &self,
        path: String,
        decoder: &Decoder,
        compact: bool,
        failure_role: Option<FailureRole>,
    ) -> Row {
        let data = self.output.as_deref().filter(|_| self.failed());
        let input = self.call_input();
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
            failure_role,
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

    fn visit(&self, path: String, decoder: &Decoder, report: &mut Report, handled: bool) {
        report.frame_count += 1;
        report.failed_count += usize::from(self.failed());
        if let Some(rows) = &mut report.frames {
            let role = self.failed().then(|| match report.diagnosis.as_ref() {
                _ if handled => FailureRole::Handled,
                Some(d) if d.candidate_path == path => FailureRole::Candidate,
                Some(d)
                    if d.candidate_path
                        .strip_prefix(&path)
                        .is_some_and(|s| s.starts_with('.')) =>
                {
                    FailureRole::Propagated
                }
                _ => FailureRole::Uncertain,
            });
            rows.push(self.row(path.clone(), decoder, false, role))
        }
        for (i, child) in self.calls.iter().enumerate() {
            child.visit(
                format!("{path}.{i}"),
                decoder,
                report,
                handled || !self.failed(),
            )
        }
    }

    fn diagnose(
        &self,
        decoder: &Decoder,
        mut mapper: Option<crate::sourcemap::Mapper>,
        meta: &mut Metadata,
    ) -> Diagnosis {
        let (current, hops, evidence) = self.failure_path(decoder);
        let path = hops.last().expect("root hop").path.clone();
        let location = mapper
            .as_mut()
            .and_then(|m| match m.locate(self, current, &path, meta) {
                Ok(location) => Some(location),
                Err(code) => {
                    meta.warn(code, current.to);
                    None
                }
            });
        let frame = current.row(path.clone(), decoder, true, Some(FailureRole::Candidate));
        let explanation = match &frame.decoded {
            Some(decoded) => diagnosis::explain(decoded),
            None => {
                let selector = current.output.as_deref().and_then(|b| b.first_chunk::<4>());
                let known =
                    selector.is_some_and(|s| decoder.recognizes(&current.abi_targets(), *s));
                diagnosis::undecoded(frame.error.as_deref(), selector.is_some(), known)
            }
        };
        Diagnosis {
            swap_output: diagnosis::swap_output(frame.decoded.as_ref()),
            amounts: crate::token::amounts(frame.decoded.as_ref(), frame.token.as_ref()),
            location,
            explanation,
            path: hops,
            candidate_path: path,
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
    frame.visit("0".into(), decoder, &mut report, false);
    report
}

mod render;
