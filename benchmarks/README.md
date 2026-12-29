# Ethereum diagnosis benchmark

Run both CLI views on the same 50 saved calls, without RPC access or ABI lookups.

```sh
cargo test --locked --test diagnosis_benchmark -- --nocapture
```

[The manifest](cases.json) lists the transaction hash, block number, status,
candidate path, evidence and diagnostic code. Three cases also check exact
shortfalls. Each file in `mainnet/` is the complete JSON result of
`debug_traceTransaction` with `{"tracer":"callTracer"}` from Ethereum mainnet
(chain ID 1, dRPC). Only the RPC envelope and whitespace changed. To recheck
a sample, compare its public hash and receipt, then inspect the call tree
using a trusted historical node. Providers may differ in error spelling.

## Selection and labels

- 14 failures from blocks 23100000–23100014 and 24 from 23900000–23900031.
  We selected bounded-size traces, reducing repeated targets and including
  empty reverts, out-of-gas failures, invalid opcodes and nested calls.
- Four successful calls at block 23100000 plus the two existing
  [mainnet smoke cases](../tests/mainnet.rs).
- Six targeted failures covering router wrappers, allowance, balance and deadlines.
  For example, inspect [this router transaction](https://etherscan.io/tx/0x8f7aa4b13d2a202af3815c7bca37e925e5eaffd2645583225d5c6352211a88e7).
  The router reports command 0. Its nested message matches the only failed
  child's `SignatureExpired(uint256)` payload.

We checked receipt status and gas against each trace. The manifest records
manual expectations from the failed branches, raw payloads and signatures.
For equal bytes, follow only a unique failed child. For a wrapper, check the
actual message against the child output. Stop at a mismatch. Three traces
(starting `0x57afde53`, `0x27f7acc2` and `0x6d4ad294`) include an RPC reason
with noncanonical string padding or length. Their decoded value must stay null.

These are regression labels for observable evidence. They cannot establish
the actual cause of every revert. The selection favors failures and includes
cases used during development. Use separate held-out data before estimating
accuracy on arbitrary transactions. Synthetic tests in [tests/cli.rs](../tests/cli.rs)
cover ambiguous siblings, successful parents that handle failed calls,
invalid wrappers and address or selector mismatches.

## Offline comparison

Measured on this manifest without external ABIs. A decoded candidate has
a non-null `diagnosis.frame.decoded`, including standard `Error(string)`.
Byte totals count stdout including its final newline for each transaction.

| Metric | 0.1.0 (e78b449) | 0.2.0 |
| --- | ---: | ---: |
| Decoded candidates among 45 failed transactions | 13 | 20 |
| Paths following a wrapped error | 0 | 3 |
| Stops at an unmatched child | 11 | 8 |
| Successful transactions with a diagnosis | 0 | 0 |
| Summary JSON bytes, 50 transactions | 40,833 | 60,018 |
| Full JSON bytes, 50 transactions | 442,788 | 466,550 |

The three paths that changed all move from `0` to `0.0` at a router wrapper.
The larger summaries include the path, evidence and a suggested check.
