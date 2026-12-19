# Intus

A Rust CLI built with Alloy for investigating failed EVM transactions.

## Getting started

With stable Rust installed, run these commands from the project root.

```sh
cargo run -- --help
cargo run -- check 0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
cargo test --locked
```

The initial `check` command validates a 32-byte transaction hash locally and
prints its normalized hex representation. It does not query a node or verify
that the transaction exists.

## Roadmap

- Fetch call trees via `debug_traceTransaction` with the call tracer.
- Decode revert data, including Solidity panics and ABI-defined custom errors.
- Distinguish handled failures from reverts that propagate to the top-level call.
