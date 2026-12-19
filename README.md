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
serde_json's nesting limit. Opcode traces, source maps and local replay are
outside this release.

## Interpreting results

- The root frame determines transaction status. A successful parent can handle
  a failed child. The failed count includes every failed frame, including the root.
- Starting at a failed root, follow a child only when exactly one failed child
  returns identical nonempty bytes. Stop at a leaf, a mismatch or ambiguity.
  Contracts may fabricate or wrap errors. A candidate is a hypothesis.
- Built-in decoders cover Error(string), Panic(uint256), ERC20InsufficientBalance
  and ERC20InsufficientAllowance. Token values use raw units.
- Supply trusted ABI arrays or compiler artifacts with an abi field. ABIs apply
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
