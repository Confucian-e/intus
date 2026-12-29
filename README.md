<p align="center">
  <img src="docs/intus.svg" width="128" height="128" alt="Intus logo">
</p>
<h1 align="center">Intus</h1>
<p align="center"><em>Veritas intus.</em></p>
<p align="center"><strong>Trace an EVM revert from the transaction hash to the failing call.</strong><br>
A read-only CLI built with Rust and Alloy, with JSON output for scripts and AI agents.</p>
<p align="center">
  <a href="#install">Install</a> ·
  <a href="#try-it-offline">Offline demo</a> ·
  <a href="#trace-a-transaction">Live trace</a> ·
  <a href="#scripts-and-ai-agents">Agent API</a> ·
  <a href="docs/reference.md">Reference</a>
</p>

Four calls failed in [this Ethereum swap](https://etherscan.io/tx/0xfd1d16f41af8fa623da2cd596b102b0a7d668fc19723b3e3fef3fe89b3d8fd20). Which one should you inspect first?

```text
intus   ·   Ethereum
✗ Reverted   ·   178,227 gas   ·   11 calls, 4 failed
0xfd1d16…d8fd20

Trace
MetaSwap.swap()  ✗ propagated  CALL
└─ Spender.swap()  ✗ propagated  CALL
   └─ 0x7CDf68…26E313.0x92f5f037  ✗ propagated  DELEGATECALL
      └─ AggregationRouterV5.unoswap()  ✗ candidate  CALL
         ├─ WETH9.deposit()  CALL
         ├─ WETH.transfer()  0.0574925 WETH  CALL
         ├─ UniswapV2Pair.getReserves()  STATICCALL
         └─ UniswapV2Pair.swap()  CALL
            ├─ BOOM.transfer()  16,769,079.390599254 BOOM  CALL
            ├─ BOOM.balanceOf()  STATICCALL
            └─ WETH9.balanceOf()  STATICCALL

Failure
  Candidate 0.0.0.0 · matching revert bytes
  0x1111111254EEB25477B68fb85Ed929f73A960582  unoswap(address,uint256,uint256,uint256[])
  ReturnAmountIsNotEnough()
  Swap output was below the minimum required amount.

Next check
  Compare the quoted minimum with the route's output at execution time.
```

**Start with `AggregationRouterV5.unoswap()`.** The router returned
`0xf32bec2f`, which its verified ABI identifies as `ReturnAmountIsNotEnough()`.
The same bytes propagated back through three callers. One adapter had no
available ABI, so Intus kept its selector visible. The transfers show what
the swap attempted. The revert rolled them back.

## Install

With a recent stable Rust toolchain, install the tagged release from GitHub.

```sh
cargo install --locked --git https://github.com/Confucian-e/intus.git --tag v0.2.0 intus
intus --version
```

Intus runs as a single executable. It never needs a wallet, a signing key,
or a background service.

## Try it offline

Start with a [real router failure](https://etherscan.io/tx/0x8f7aa4b13d2a202af3815c7bca37e925e5eaffd2645583225d5c6352211a88e7).
Run the saved trace without an RPC endpoint or API key.

```sh
git clone --branch v0.2.0 https://github.com/Confucian-e/intus.git
cd intus
cargo run --locked -- --summary --file benchmarks/mainnet/0x8f7aa4b13d2a202af3815c7bca37e925e5eaffd2645583225d5c6352211a88e7.json
```

```text
Failure
  Candidate 0.0 · wrapped revert bytes
  0x000000000022D473030F116dDEE9F6B43aC78BA3  CALL
  SignatureExpired(uint256)
  Signature expired at timestamp 1783553332.

Failure path
  0  CALL  0x66a989…dBA8Af.0x3593564c  · ExecutionFailed command 0
  0.0  CALL  0x000000…C78BA3.0x2b67b570  · candidate

Next check
  Compare the signed deadline with the block timestamp.
```

The router wrapped the child's error in `ExecutionFailed(uint256,bytes)`.
Intus matched the inner bytes to one failed call. The full view includes
the rest of the tree. See [50 saved mainnet cases](benchmarks/README.md)
for more examples.

For a local contract with matching compiler output, try source mapping.

```sh
cargo run --locked -- --file fixtures/source-map/trace.json \
  --opcodes fixtures/source-map/opcodes.json \
  --runtime-code fixtures/source-map/code.json \
  --build-info fixtures/source-map/build-info.json
```

The included Anvil trace has two `REVERT` instructions. The outer router
propagates the error at PC 170. Intus follows the matching bytes into
`Vault.withdraw` and maps PC 140 to the Solidity expression that failed.

```text
Source
  src/Example.sol:5:9  ·  REVERT at PC 140
  3 │ contract Vault {
  4 │     function withdraw(uint amount) external pure {
  5 │         require(amount <= 10, "limit");
    │         ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  6 │     }
  7 │ }
```

For your own project, use `forge build --build-info` with the deployed
revision and compiler settings. Pass the matching combined build JSON with
`--build-info`. Intus checks the bytecode before reporting a location.
[How source mapping works](docs/reference.md#locate-a-failure-in-solidity)

## Trace a transaction

Set `INTUS_RPC_URL` to a trusted endpoint on the transaction's network.
It must support `debug_traceTransaction` with Geth's `callTracer`. The
example below needs historical Ethereum mainnet data.

```sh
TX_HASH=0xfd1d16f41af8fa623da2cd596b102b0a7d668fc19723b3e3fef3fe89b3d8fd20

# Start with the call tree from your RPC.
intus "$TX_HASH"

# Reproduce the opening example with verified ABIs and token units.
intus "$TX_HASH" --chain ethereum --auto-abi --tokens
```

**Privacy.** `--auto-abi` shares chain ID and contract addresses with
Sourcify. A configured `ETHERSCAN_API_KEY` enables Etherscan fallback.
External ABI lookups are off by default. For private deployments, use
`--no-auto-abi --abi ./Contract.json`. Keep endpoint secrets in the environment.

| What you want to inspect | Command |
| --- | --- |
| Failure path, reason and next check | `intus "$TX_HASH" --summary` |
| Decoded inputs and return values | `intus "$TX_HASH" --auto-abi -v` |
| Proxy implementation at the receipt block | `intus "$TX_HASH" --resolve-proxy` |
| Solidity source around a revert | `intus "$TX_HASH" --build-info "$BUILD_INFO"` |
| A saved call tree from stdin | `intus --file - --json < trace.json` |
| All trace flags | `intus trace --help` |

Use [config.example.json](config.example.json) to set network defaults.
The [reference](docs/reference.md) covers RPC precedence, local caching,
ERC-20 quantities, proxy detection and lookup limits.

## Reading the evidence

- **Status comes from the root call.** A contract can catch a child revert
  and still succeed. The failed count includes every failed frame.
- **The candidate is a starting point.** Intus follows a failed child only
  when exactly one child matches the parent's nonempty revert bytes or
  a recognized wrapper's inner error. Ambiguous or unrecognized propagation
  stops the search. Inspect the [path evidence](docs/reference.md#interpreting-results).
- **Metadata can be incomplete.** Check warnings and raw data if an ABI is
  missing. Historical storage reflects the end of the block. A proxy could
  have changed implementations later in the same block.

## Scripts and AI agents

`--json` emits one versioned document on stdout. Use `--summary` to omit
the frame list. This example runs from the repository root with `jq`.

```sh
intus --file fixtures/revert.json --json --summary |
  jq '.report | {status, path: .diagnosis.candidate_path,
    error: .diagnosis.frame.decoded.signature, reason: .diagnosis.frame.decoded.reason}'
```

```json
{
  "status": "reverted",
  "path": "0.1",
  "error": "Panic(uint256)",
  "reason": "arithmetic overflow or underflow"
}
```

**A reverted transaction can exit with code 0.** That means analysis
completed. Read `report.status` for the transaction outcome. For a nonzero
exit, inspect `code`, `message` and `retryable` in the error document.

| Exit | Meaning |
| --- | --- |
| 0 | Analysis or validation completed |
| 2 | Invalid arguments, configuration or input |
| 3 | Transport failure or provider limit |
| 4 | RPC rejection, missing trace or invalid response |

Run `intus schema` for the JSON Schema. See [AGENTS.md](AGENTS.md) for
evidence fields, precision, retry handling and untrusted trace data.

## Development

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

The default suite uses local fixtures and loopback HTTP servers. With
`INTUS_RPC_URL` set to a historical Ethereum RPC, run the optional
[mainnet smoke test](tests/mainnet.rs) with
`cargo test --locked --test mainnet -- --ignored`.

When reporting an issue, include the Intus version, the command with secrets
removed, and a minimal trace or public transaction hash if safe to share.

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE),
at your option.
