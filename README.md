# Intus

Inspect EVM call trees and diagnose failed transactions with Rust and Alloy.

## Try a trace

From the repository root with stable Rust installed, run the bundled synthetic trace.

```sh
cargo run --locked -- trace --file fixtures/revert.json
cargo run --locked -- trace --file fixtures/revert.json --summary --json
```

The root reverted. Child 0.0 also failed, but only 0.1 returned the same panic
bytes as the root. Intus points to 0.1 and explains panic code 0x11 as
arithmetic overflow or underflow.

Install locally with `cargo install --locked --path .`. For live traces, set
`INTUS_RPC_URL` to a trusted HTTP(S) endpoint on the transaction's network
with `debug_traceTransaction` and Geth `callTracer` support.
`--rpc-url` overrides this setting and can expose API keys in process listings.

```sh
intus check "$TX_HASH"
intus trace "$TX_HASH"
intus trace "$TX_HASH" --abi ./Token.json --abi ./Router.json --json
intus trace --file - --json < fixtures/revert.json
intus schema
```

`check` validates the hash locally. `trace --file` accepts a raw callTracer
frame or JSON-RPC envelope. Each frame needs type, from and input. RPC requests
have a 30-second timeout. Inputs are limited to 32 MiB each and subject to
serde_json's nesting limit. Local replay is outside this release.

## Locate a failure in Solidity

Use the build-info from the deployed revision with the same compiler,
optimizer, libraries and metadata settings. For Foundry, generate it with
`forge build --build-info`. Choose the JSON file for the relevant compilation
from `out/build-info/`. Intus expects one combined solc input/output document
with source contents, source IDs, bytecode and source maps. A standalone
contract ABI or split build-info file is insufficient.

```sh
intus trace "$TX_HASH" --build-info "$BUILD_INFO" --summary --json
```

This opt-in mode requests a second debug_traceTransaction with structLogs.
For runtime code it uses the candidate frame's code address at the receipt
block, including the delegate target for a failed DELEGATECALL. The provider
must support historical eth_getCode. A same-block upgrade or redeployment
can change block-end code. For CREATE and CREATE2 the input supplies initcode.

Try the offline fixture from a local Anvil transaction. The fixture retains
the relevant build output, call boundaries and terminal opcodes.

```sh
cargo run --locked -- trace --file fixtures/source-map/trace.json \
  --opcodes fixtures/source-map/opcodes.json \
  --runtime-code fixtures/source-map/code.json \
  --build-info fixtures/source-map/build-info.json
```

The Vault frame fails at PC 140 in src/Example.sol, line 5, column 9.
The Router propagates that error at PC 170. Supply logs from the same
transaction and the candidate's runtime code as a JSON hex string or an
eth_getCode response. Skip --runtime-code for creation frames.

Intus aligns call types, sibling positions and depth. It checks the code
against the build, allowing compiler-declared library links and immutable
ranges. It converts the PC to an instruction index before reading the
[Solidity source map](https://docs.soliditylang.org/en/latest/internals/source_mappings.html).
The location describes the terminal REVERT or INVALID in the failure
candidate. Optimized builds can associate a broad span with an instruction.
Generated code, missing logs, mismatches and ambiguous builds may leave
the location absent. Inspect report.enrichment.warnings for details.
Only embedded source text is used. No source path in a build is opened.

## Decode a call

Try the same synthetic WETH transfer offline and with a live ABI lookup.

```sh
cargo run --locked -- trace --file fixtures/transfer.json --abi fixtures/transfer-abi.json --json
cargo run --locked -- trace --file fixtures/transfer.json --auto-abi --chain-id 1 --json
```

Both paths should decode transfer(address,uint256), an amount of 42 raw
units and a boolean true result when an ABI is available. This fixture
illustrates encoding only. It does not represent a mined transaction.

For a live transaction set INTUS_RPC_URL and run the following command.

```sh
intus trace "$TX_HASH" --auto-abi --resolve-proxy --json
```

### Verified ABIs

With `--auto-abi`, Intus queries eth_chainId for live transactions. For a
saved trace supply `--chain-id`. Intus sends the chain ID and relevant contract
addresses to the [Sourcify v2 API](https://docs.sourcify.dev/docs/api/).
Use `--sourcify-url` for a trusted compatible base URL. No API key is needed
for the public endpoint. Without this flag group, no ABI requests are made.

Intus checks the returned address, chain and verification status. Remote
ABIs are scoped to the frame target and its implementation chain. Local
`--abi` files apply globally. Remote metadata describes a verified address
and may differ from code deployed at a historical block. Lookups are cached
per run, with at most 32 addresses, 2 MiB per response and a 6-second timeout
per request. Intus stops starting lookups after 20 seconds or a rate limit.
Missing metadata produces warnings and partial results.

### Proxy evidence

Intus automatically detects a single DELEGATECALL that forwards the input
and returns matching output and status. This is a per-call inference, and
library calls can look similar. Multiple delegates are left unresolved.

For live traces, `--resolve-proxy` also checks CALL and STATICCALL targets
without delegate children at the receipt block. It recognizes the canonical
45-byte [ERC-1167 clone](https://eips.ethereum.org/EIPS/eip-1167), the
[ERC-1967 implementation and beacon slots](https://eips.ethereum.org/EIPS/eip-1967)
and beacon implementation(). The RPC provider must support historical code,
storage and calls. Up to eight distinct targets are inspected, with no new
target started after 20 seconds. Block-end state can reflect later upgrades
in the same block. Intus never substitutes latest state.

## Interpreting results

- The root frame determines transaction status. A successful parent can handle
  a failed child. The failed count includes every failed frame, including the root.
- Starting at a failed root, follow a child only when exactly one failed child
  returns identical nonempty bytes. Stop at a leaf, a mismatch or ambiguity.
  Contracts may fabricate or wrap errors. A candidate is a hypothesis.
- Built-in decoders cover Error(string), Panic(uint256), ERC20InsufficientBalance
  and ERC20InsufficientAllowance. Token values use raw units.
- Supply trusted ABI arrays or compiler artifacts with an abi field. Local ABIs apply
  across the tree. Function names are selector hints. Error arguments must
  round-trip to the original encoding. Unknown or ambiguous data stays raw.

See [Agent integration](AGENTS.md) for the machine interface and exit codes.

## Development

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The HTTP integration test uses an ephemeral loopback port. No provider account is required.
