# Intus reference

[Quick start](../README.md) · [Agent interface](../AGENTS.md)

## Configuration

Intus reads an optional JSON file from `--config PATH`, INTUS_CONFIG or
`$XDG_CONFIG_HOME/intus/config.json` (default `~/.config/intus/config.json`),
in that order. Files in the working directory are never auto-loaded.
Use [config.example.json](../config.example.json) as a starting point. Prefer environment variables for
secrets. Command-line URLs may appear in shell history and process listings.

```json
{
  "networks": {"ethereum": "https://your-mainnet-provider.example"},
  "auto_abi": false,
  "resolve_proxy": false,
  "tokens": false,
  "no_cache": false
}
```

RPC priority is --rpc-url, INTUS_RPC_URL, a networks entry for --chain, then
rpc_url in the config. Network keys use numeric IDs or lowercase names.
--chain verifies the connected chain before tracing. Unknown numeric chains
are supported. Without --chain, an unavailable eth_chainId only adds a warning.
For offline inputs use --chain-id to label the file. Configured online lookups
do not activate for files without an explicit --auto-abi.

For a single-command live workflow set rpc_url or INTUS_RPC_URL and, if
sharing addresses is acceptable, enable auto_abi in the config. Use
--no-auto-abi, --no-resolve-proxy, --no-tokens or --no-cache to disable
individual features. JSON input is limited to 32 MiB per file or RPC reply
and subject to serde_json's nesting limit. Trace requests time out after
30 seconds and auxiliary RPC requests after 6 seconds.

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

### Verified ABIs and names

--auto-abi sends chain ID and contract addresses to the
[Sourcify v2 API](https://docs.sourcify.dev/docs/api/). Intus checks the
address, chain and verification status. A configured ETHERSCAN_API_KEY
(or etherscan_api_key in the config) enables the
[Etherscan V2 fallback](https://docs.etherscan.io/api-reference/endpoint/getsourcecode).
Similar-match responses are rejected. A custom --sourcify-url disables
Etherscan. Avoid public lookups for private networks.

At most 32 addresses are looked up with up to four concurrent requests.
Custom servers and keyed fallback use sequential requests. New batches stop
after 20 seconds or a rate limit. Individual request timeout is 6 seconds.
Response limits are 2 MiB for Sourcify and 8 MiB for Etherscan. Missing
metadata leaves raw selectors and warnings. Verified metadata may differ
from code deployed at a historical block.

### ERC-20 quantities

For standard transfer or transferFrom calls with recognized insufficient
allowance or balance errors, live mode queries symbol and decimals through
the RPC at the receipt block. --tokens extends lookups to other transfer
calls. DELEGATECALL preserves the storage address. These are selector and
contract metadata hints, not proof that a transfer settled. A reverted
transaction rolls back transfers. Inspect the token address as well as the
untrusted symbol. Intus accepts string and bytes32 symbols up to 32 printable
ASCII bytes. Missing metadata leaves raw integers. No floating point is used.
Up to eight targets are queried, with no new target started after 12 seconds.

### Local cache

Successful ABI, name and token lookups expire after 24 hours in
`$XDG_CACHE_HOME/intus` (default `~/.cache/intus`, override with cache_dir).
Keys separate networks and providers, and token keys include the historical
block. The files include contract addresses. Treat the cache as private and
use --no-cache to bypass reads and writes. Expired entries are replaced on
a subsequent successful lookup. No daemon, database or signing key is needed.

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
- Supply trusted ABI arrays or compiler artifacts with an abi field. Local ABIs apply
  across the tree. Function names are selector hints. Error arguments must
  round-trip to the original encoding. Unknown or ambiguous data stays raw.

See [Agent integration](../AGENTS.md) for the machine interface and exit codes.

### Reading a failure path

Use `--summary` for the candidate, relevant path and next check. Add `--json`
for the exact same diagnosis as the full report, with `frames` set to null.
The path includes the root and the candidate. Each nonterminal hop has a
`link` describing how its output matches the next failed child.

| Link | What Intus matched |
| --- | --- |
| `matching_revert_data` | Nonempty return bytes match the child's entire output. |
| `wrapped_revert_data` | A recognized wrapper embeds the child's entire nonempty output. |

The [router error](https://github.com/Uniswap/universal-router/blob/main/contracts/interfaces/IUniversalRouter.sol)
`ExecutionFailed(uint256,bytes)` uses argument 1. The first argument is a command
index, independent of child position. For [WrappedError](https://github.com/Uniswap/v4-core/blob/main/src/libraries/CustomRevert.sol)
`(address,bytes4,bytes,bytes)`, argument 2 must match. The target address and
function selector must also match the child. The details field is ignored.
All indices start at zero. Both wrappers must decode unambiguously and
round-trip through their ABI. Intus never searches arbitrary byte substrings.

Only a single matching failed child qualifies, counting direct and wrapped
matches together. A complete path uses `top_level`, `matching_revert_data` or
`wrapped_revert_data` (at least one wrapper). If several children qualify,
`ambiguous_children` takes precedence. If failed children exist but none
qualifies, the result is `unmatched_child_failure`. Earlier links remain
available. Contracts may fabricate errors, so the candidate is tentative.

Full reports mark failures with `failure_role`. The candidate's ancestors on
the path are `propagated`. A successful ancestor means `handled`. Other failed
calls are `uncertain` and may still be relevant. A successful root always
has a null diagnosis.

### Diagnostic rules

`diagnosis.explanation` provides a code such as `erc20.insufficient_allowance`,
a category and a suggested check. Read the actual arguments from
`diagnosis.frame.decoded`. The [built-in rules](../src/diagnosis.rs) cover
Solidity errors and panics, [ERC-6093](https://eips.ethereum.org/EIPS/eip-6093)
token errors, common access and pause errors, permit failures, router
deadlines and swap limits. These rules work offline. A signature match alone
cannot identify a protocol or verify a contract's claims. Revert strings
are untrusted text and never select a suggested action.

- `amounts` reports ERC-20 balance or allowance and ERC-1155 balance errors.
  ERC-1155 quantities are raw and include a separate `token_id`.
- `ReturnAmountIsNotEnough(uint256,uint256)` provides `swap_output.actual`,
  `minimum` and `shortfall` in raw units. The zero-argument version has no
  amounts. A negative difference produces a null shortfall.
- `abi.custom_error` means an ABI decoded the error without a dedicated rule.
  `abi.unverified_payload` means a known selector could not be decoded
  uniquely and canonically. Check the raw data even when the node supplies
  a revert reason. `unknown.selector` indicates no matching ABI signature.
- Consumers with exhaustive matches should handle the new
  `wrapped_revert_data` evidence value and refresh `intus schema`.
