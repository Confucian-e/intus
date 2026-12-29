//! Deterministic explanations for canonical ABI errors. Never use free-form
//! revert messages to infer protocol identity, amounts or suggested actions.
use crate::decode::Decoded;
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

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

const SWAP_OUTPUT: &str = "ReturnAmountIsNotEnough(uint256,uint256)";
pub const EXECUTION_FAILED: &str = "ExecutionFailed(uint256,bytes)";
pub const WRAPPED_ERROR: &str = "WrappedError(address,bytes4,bytes,bytes)";

#[derive(Clone, Copy, Serialize, JsonSchema)]
pub struct Explanation {
    pub code: &'static str,
    pub category: &'static str,
    pub suggestion: &'static str,
}

struct Rule {
    signature: &'static str,
    summary: &'static str,
    explanation: Explanation,
}

const fn rule(
    signature: &'static str,
    code: &'static str,
    category: &'static str,
    summary: &'static str,
    suggestion: &'static str,
) -> Rule {
    Rule {
        signature,
        summary,
        explanation: Explanation {
            code,
            category,
            suggestion,
        },
    }
}

const BALANCE: &str = "Compare the sender's balance with the requested amount at execution time.";
const APPROVAL: &str =
    "Check the token, owner and spender against the allowance at execution time.";
const RECEIVER: &str = "Check the recipient address and its support for this transfer.";
const OPERATOR: &str = "Check the operator address and the owner's approvals for this token.";
const OUTPUT: &str = "Compare the quoted minimum with the route's output at execution time.";
const INPUT: &str = "Compare the maximum input with the amount required by the route.";
const PATH: &str = "Inspect failed children in the full trace and compare their revert data.";
const MINIMUM: &str = "Swap output was below the minimum required amount.";
const MAXIMUM: &str = "The swap required more than the maximum input.";

// Keep the signature, user-facing explanation and machine code together.
const RULES: &[Rule] = &[
    rule(
        "Error(string)",
        "solidity.revert",
        "revert",
        "",
        "Check the condition that emitted this revert message.",
    ),
    rule(
        "Panic(uint256)",
        "solidity.panic",
        "panic",
        "",
        "Inspect the failing expression and its inputs for this panic code.",
    ),
    rule(
        "InvalidNonce()",
        "authorization.invalid_nonce",
        "authorization",
        "The supplied nonce was rejected.",
        "Compare the signed nonce with the one expected by this contract.",
    ),
    rule(
        "SignatureExpired(uint256)",
        "authorization.signature_expired",
        "deadline",
        "",
        "Compare the signed deadline with the block timestamp.",
    ),
    rule(
        "InvalidContractSignature()",
        "authorization.invalid_contract_signature",
        "authorization",
        "The contract signature was rejected.",
        "Check the signer's contract and its signature validation result.",
    ),
    rule(
        "InvalidSignatureLength()",
        "authorization.invalid_signature_length",
        "authorization",
        "Invalid signature length.",
        "Check the signature format expected by the verifier.",
    ),
    rule(
        "ERC2612InvalidSigner(address,address)",
        "erc2612.invalid_signer",
        "authorization",
        "",
        "Compare the signer with the owner and check the permit domain and nonce.",
    ),
    rule(
        EXECUTION_FAILED,
        "router.execution_failed",
        "wrapper",
        "",
        PATH,
    ),
    rule(
        WRAPPED_ERROR,
        "evm.wrapped_error",
        "wrapper",
        "The caller reported a wrapped failure.",
        PATH,
    ),
    rule(
        "ERC20InsufficientBalance(address,uint256,uint256)",
        "erc20.insufficient_balance",
        "balance",
        "",
        BALANCE,
    ),
    rule(
        "ERC20InsufficientAllowance(address,uint256,uint256)",
        "erc20.insufficient_allowance",
        "approval",
        "",
        APPROVAL,
    ),
    rule(
        "ERC20InvalidSender(address)",
        "erc20.invalid_sender",
        "transfer",
        "Invalid token sender.",
        "Check the sender address.",
    ),
    rule(
        "ERC20InvalidReceiver(address)",
        "erc20.invalid_receiver",
        "transfer",
        "Invalid token recipient.",
        RECEIVER,
    ),
    rule(
        "ERC20InvalidApprover(address)",
        "erc20.invalid_approver",
        "approval",
        "Invalid allowance owner.",
        APPROVAL,
    ),
    rule(
        "ERC20InvalidSpender(address)",
        "erc20.invalid_spender",
        "approval",
        "Invalid spender.",
        APPROVAL,
    ),
    rule(
        "ERC721InvalidOwner(address)",
        "erc721.invalid_owner",
        "ownership",
        "Invalid NFT owner.",
        "Check the address used for the ownership query.",
    ),
    rule(
        "ERC721NonexistentToken(uint256)",
        "erc721.nonexistent_token",
        "ownership",
        "",
        "Check the collection, token ID and mint or burn history.",
    ),
    rule(
        "ERC721IncorrectOwner(address,uint256,address)",
        "erc721.incorrect_owner",
        "ownership",
        "",
        "Compare the transfer's from address with ownerOf at execution time.",
    ),
    rule(
        "ERC721InvalidSender(address)",
        "erc721.invalid_sender",
        "transfer",
        "Invalid NFT sender.",
        "Check the sender and ownership of the token ID.",
    ),
    rule(
        "ERC721InvalidReceiver(address)",
        "erc721.invalid_receiver",
        "transfer",
        "Invalid NFT recipient.",
        RECEIVER,
    ),
    rule(
        "ERC721InsufficientApproval(address,uint256)",
        "erc721.insufficient_approval",
        "approval",
        "",
        OPERATOR,
    ),
    rule(
        "ERC721InvalidApprover(address)",
        "erc721.invalid_approver",
        "approval",
        "Invalid NFT approver.",
        OPERATOR,
    ),
    rule(
        "ERC721InvalidOperator(address)",
        "erc721.invalid_operator",
        "approval",
        "Invalid NFT operator.",
        OPERATOR,
    ),
    rule(
        "ERC1155InsufficientBalance(address,uint256,uint256,uint256)",
        "erc1155.insufficient_balance",
        "balance",
        "",
        BALANCE,
    ),
    rule(
        "ERC1155InvalidSender(address)",
        "erc1155.invalid_sender",
        "transfer",
        "Invalid token sender.",
        "Check the sender address.",
    ),
    rule(
        "ERC1155InvalidReceiver(address)",
        "erc1155.invalid_receiver",
        "transfer",
        "Invalid token recipient.",
        RECEIVER,
    ),
    rule(
        "ERC1155MissingApprovalForAll(address,address)",
        "erc1155.missing_approval_for_all",
        "approval",
        "",
        OPERATOR,
    ),
    rule(
        "ERC1155InvalidApprover(address)",
        "erc1155.invalid_approver",
        "approval",
        "Invalid token approver.",
        OPERATOR,
    ),
    rule(
        "ERC1155InvalidOperator(address)",
        "erc1155.invalid_operator",
        "approval",
        "Invalid operator.",
        OPERATOR,
    ),
    rule(
        "ERC1155InvalidArrayLength(uint256,uint256)",
        "erc1155.invalid_array_length",
        "transfer",
        "",
        "Compare the token ID and quantity arrays in the batch.",
    ),
    rule(
        "OwnableUnauthorizedAccount(address)",
        "ownable.unauthorized_account",
        "access",
        "",
        "Compare the effective caller with the contract owner.",
    ),
    rule(
        "OwnableInvalidOwner(address)",
        "ownable.invalid_owner",
        "ownership",
        "The new owner address is invalid.",
        "Check the proposed owner address.",
    ),
    rule(
        "AccessControlUnauthorizedAccount(address,bytes32)",
        "access.missing_role",
        "access",
        "",
        "Check hasRole for the reported role and account at execution time.",
    ),
    rule(
        "AccessControlBadConfirmation()",
        "access.bad_confirmation",
        "access",
        "Role renunciation confirmation failed.",
        "Compare the confirmation address with the caller.",
    ),
    rule(
        "EnforcedPause()",
        "pausable.paused",
        "access",
        "The contract is paused.",
        "Check the contract's pause state at execution time.",
    ),
    rule(
        "ExpectedPause()",
        "pausable.expected_pause",
        "access",
        "The operation requires a paused contract.",
        "Check the contract's pause state at execution time.",
    ),
    rule(SWAP_OUTPUT, "swap.minimum_output", "swap", MINIMUM, OUTPUT),
    rule(
        "ReturnAmountIsNotEnough()",
        "swap.minimum_output",
        "swap",
        MINIMUM,
        OUTPUT,
    ),
    rule(
        "V2TooLittleReceived()",
        "swap.minimum_output",
        "swap",
        MINIMUM,
        OUTPUT,
    ),
    rule(
        "V3TooLittleReceived()",
        "swap.minimum_output",
        "swap",
        MINIMUM,
        OUTPUT,
    ),
    rule(
        "V2TooMuchRequested()",
        "swap.maximum_input",
        "swap",
        MAXIMUM,
        INPUT,
    ),
    rule(
        "V3TooMuchRequested()",
        "swap.maximum_input",
        "swap",
        MAXIMUM,
        INPUT,
    ),
    rule(
        "TransactionDeadlinePassed()",
        "swap.deadline_passed",
        "deadline",
        "The transaction deadline passed.",
        "Compare the encoded deadline with the block timestamp.",
    ),
];

pub fn signatures() -> impl Iterator<Item = &'static str> {
    RULES.iter().map(|rule| rule.signature)
}

fn lookup(signature: &str) -> Option<&'static Rule> {
    RULES.iter().find(|r| r.signature == signature)
}

pub fn reason(signature: &str, args: &[Value]) -> Option<String> {
    let arg = |i: usize| args.get(i).and_then(Value::as_str);
    Some(match signature {
        "Error(string)" => arg(0)?.to_owned(),
        "Panic(uint256)" => panic_reason(arg(0)?).into(),
        "SignatureExpired(uint256)" => format!("Signature expired at timestamp {}.", arg(0)?),
        "ERC2612InvalidSigner(address,address)" => {
            format!("Signer {} differs from owner {}.", arg(0)?, arg(1)?)
        }
        EXECUTION_FAILED => format!("Command at index {} failed.", arg(0)?),
        "ERC20InsufficientAllowance(address,uint256,uint256)" => format!(
            "Insufficient allowance for {} (available {}, required {}, raw units)",
            arg(0)?,
            arg(1)?,
            arg(2)?
        ),
        "ERC20InsufficientBalance(address,uint256,uint256)" => format!(
            "Insufficient balance for {} (available {}, required {}, raw units)",
            arg(0)?,
            arg(1)?,
            arg(2)?
        ),
        "ERC721NonexistentToken(uint256)" => format!("Token {} does not exist.", arg(0)?),
        "ERC721IncorrectOwner(address,uint256,address)" => format!(
            "Token {} belongs to {}. Sender was {}.",
            arg(1)?,
            arg(2)?,
            arg(0)?
        ),
        "ERC721InsufficientApproval(address,uint256)" => {
            format!("Operator {} lacks approval for token {}.", arg(0)?, arg(1)?)
        }
        "ERC1155InsufficientBalance(address,uint256,uint256,uint256)" => format!(
            "Token {} balance is {}, required {}.",
            arg(3)?,
            arg(1)?,
            arg(2)?
        ),
        "ERC1155MissingApprovalForAll(address,address)" => {
            format!("Operator {} lacks approval from {}.", arg(0)?, arg(1)?)
        }
        "ERC1155InvalidArrayLength(uint256,uint256)" => {
            format!("Batch contains {} IDs and {} values.", arg(0)?, arg(1)?)
        }
        "OwnableUnauthorizedAccount(address)" => {
            format!("Caller {} is not the contract owner.", arg(0)?)
        }
        "AccessControlUnauthorizedAccount(address,bytes32)" => {
            format!("Account {} lacks role {}.", arg(0)?, arg(1)?)
        }
        _ => lookup(signature)?.summary.into(),
    })
}

/// Result and minimum as reported by the two-argument router error.
/// The payload alone says nothing about token identity or decimals.
#[derive(Serialize, JsonSchema)]
pub struct SwapOutput {
    pub actual: String,
    pub minimum: String,
    pub shortfall: Option<String>,
}

pub fn swap_output(decoded: Option<&Decoded>) -> Option<SwapOutput> {
    let decoded = decoded.filter(|d| d.signature == SWAP_OUTPUT)?;
    let actual = decoded.arguments.first()?.as_str()?.to_owned();
    let minimum = decoded.arguments.get(1)?.as_str()?.to_owned();
    Some(SwapOutput {
        shortfall: crate::token::shortfall(&actual, &minimum),
        actual,
        minimum,
    })
}

pub fn explain(decoded: &Decoded) -> Explanation {
    lookup(&decoded.signature)
        .map(|r| r.explanation)
        .unwrap_or(Explanation {
            code: "abi.custom_error",
            category: "custom",
            suggestion: "Check the error arguments against the contract's source.",
        })
}

pub fn undecoded(error: Option<&str>, has_selector: bool, known_selector: bool) -> Explanation {
    let (code, category, suggestion) = match error {
        Some("out of gas") => (
            "evm.out_of_gas",
            "execution",
            "Check the gas forwarded to this call and its final instructions.",
        ),
        Some("invalid opcode" | "invalid opcode: INVALID") => (
            "evm.invalid_opcode",
            "execution",
            "Check the terminal opcode and the chain's EVM version.",
        ),
        _ if known_selector => (
            "abi.unverified_payload",
            "unknown",
            "Check the raw bytes and ABI for noncanonical encoding or conflicting signatures.",
        ),
        _ if has_selector => (
            "unknown.selector",
            "unknown",
            "Supply a trusted ABI for this call to decode the revert data.",
        ),
        _ => (
            "unknown.failure",
            "unknown",
            "Inspect the full call tree and terminal opcodes for this failure.",
        ),
    };
    Explanation {
        code,
        category,
        suggestion,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::Decoder;
    use alloy::primitives::keccak256;

    #[test]
    fn every_builtin_has_a_canonical_encoding_and_an_explanation() {
        let decoder = Decoder::load(vec![]).unwrap_or_else(|e| panic!("{}", e.code));
        for rule in RULES {
            let sig = rule.signature;
            let mut data = keccak256(sig)[..4].to_vec();
            let (_, args) = sig.strip_suffix(')').unwrap().split_once('(').unwrap();
            let args: Vec<_> = args.split(',').filter(|t| !t.is_empty()).collect();
            let mut tail = Vec::new();
            for ty in &args {
                let mut word = [0; 32];
                if matches!(*ty, "bytes" | "string") {
                    word[31] = (args.len() * 32 + tail.len()).try_into().unwrap();
                    tail.extend([0; 32]);
                }
                data.extend(word);
            }
            data.extend(tail);
            let d = decoder.error(&[], &data).unwrap_or_else(|| panic!("{sig}"));
            assert_eq!(d.signature, sig);
            assert_eq!(explain(&d).code, rule.explanation.code);
            assert!(!explain(&d).suggestion.is_empty());
            assert!(
                sig == "Error(string)" || d.reason.is_some_and(|reason| !reason.is_empty()),
                "{sig}"
            );
            data.push(0);
            assert!(decoder.error(&[], &data).is_none(), "{sig}");
        }
    }
}
