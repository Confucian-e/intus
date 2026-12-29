//! Follow a unique chain of observed failures. Never search arbitrary calldata
//! for byte substrings or infer command indices from call positions.
use super::*;
use crate::diagnosis::{EXECUTION_FAILED, WRAPPED_ERROR};

#[derive(Serialize, JsonSchema)]
pub(super) struct Hop {
    pub path: String,
    pub op: String,
    pub to: Option<String>,
    pub contract: Option<String>,
    pub function: Option<String>,
    pub selector: Option<String>,
    /// Evidence relating this frame to the next hop. Null on the candidate.
    pub link: Option<Link>,
}

#[derive(Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Link {
    MatchingRevertData,
    WrappedRevertData {
        signature: &'static str,
        argument_index: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        command_index: Option<String>,
    },
}

struct Wrapper {
    inner: Bytes,
    target: Option<(Address, [u8; 4])>,
    link: Link,
}

impl Wrapper {
    fn decode(error: Decoded) -> Option<Self> {
        let arg = |i: usize| error.arguments.get(i)?.as_str();
        let (signature, argument_index, command_index, target) = match error.signature.as_str() {
            EXECUTION_FAILED => (EXECUTION_FAILED, 1, Some(arg(0)?.to_owned()), None),
            WRAPPED_ERROR => (
                WRAPPED_ERROR,
                2,
                None,
                Some((arg(0)?.parse().ok()?, hex::decode_to_array(arg(1)?).ok()?)),
            ),
            _ => return None,
        };
        let inner = arg(argument_index)?.parse::<Bytes>().ok()?;
        if inner.is_empty() {
            return None;
        }
        Some(Self {
            inner,
            target,
            link: Link::WrappedRevertData {
                signature,
                argument_index,
                command_index,
            },
        })
    }

    fn matches(&self, child: &Frame) -> bool {
        child.output.as_ref() == Some(&self.inner)
            && self.target.is_none_or(|(address, selector)| {
                child.to == Some(address)
                    && child.call_input().first_chunk::<4>() == Some(&selector)
            })
    }
}

impl Frame {
    fn failure_hop(&self, path: String, decoder: &Decoder) -> Hop {
        let targets = self.abi_targets();
        let input = self.call_input();
        Hop {
            path,
            op: self.op.clone(),
            to: self.to.map(|a| a.to_string()),
            contract: targets.iter().find_map(|a| decoder.names.get(a).cloned()),
            function: decoder.function_hint(&targets, input),
            selector: input.get(..4).map(hex::encode_prefixed),
            link: None,
        }
    }

    pub(super) fn failure_path(&self, decoder: &Decoder) -> (&Self, Vec<Hop>, Evidence) {
        let mut current = self;
        let mut hops = vec![current.failure_hop("0".into(), decoder)];
        let mut evidence = Evidence::TopLevel;
        while current.calls.iter().any(Frame::failed) {
            let Some(data) = current.output.as_deref().filter(|b| !b.is_empty()) else {
                evidence = Evidence::UnmatchedChildFailure;
                break;
            };
            let wrapper = decoder
                .error(&current.abi_targets(), data)
                .and_then(Wrapper::decode);
            let mut matches = current.calls.iter().enumerate().filter(|(_, child)| {
                child.failed()
                    && (child.output.as_deref() == Some(data)
                        || wrapper.as_ref().is_some_and(|w| w.matches(child)))
            });
            let Some((index, child)) = matches.next() else {
                evidence = Evidence::UnmatchedChildFailure;
                break;
            };
            if matches.next().is_some() {
                evidence = Evidence::AmbiguousChildren;
                break;
            }
            let parent = hops.last_mut().expect("root hop");
            parent.link = Some(if child.output.as_deref() == Some(data) {
                if matches!(evidence, Evidence::TopLevel) {
                    evidence = Evidence::MatchingRevertData;
                }
                Link::MatchingRevertData
            } else {
                evidence = Evidence::WrappedRevertData;
                wrapper.expect("matched a wrapped child").link
            });
            let path = format!("{}.{index}", parent.path);
            hops.push(child.failure_hop(path, decoder));
            current = child;
        }
        (current, hops, evidence)
    }
}
