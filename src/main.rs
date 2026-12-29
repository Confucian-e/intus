mod cache;
mod config;
mod decode;
mod diagnosis;
mod enrich;
mod proxy;
mod source;
mod sourcemap;
mod token;
mod trace;

use alloy::primitives::TxHash;
use clap::{Parser, Subcommand};
use schemars::JsonSchema;
use serde::Serialize;
use std::{path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(
    version,
    about = "Inspect EVM transactions with Intus",
    after_help = "Shortcuts: intus <TX_HASH> [OPTIONS] or intus --file <PATH> [OPTIONS]. See intus trace --help."
)]
struct Cli {
    /// Emit one versioned JSON document, including on errors
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Validate and normalize a transaction hash locally
    Check { tx_hash: TxHash },
    /// Inspect a transaction via debug_traceTransaction or a saved Geth callTracer result
    Trace(Box<TraceArgs>),
    /// Print JSON Schema for --json responses
    Schema,
}
#[derive(clap::Args)]
#[command(group(clap::ArgGroup::new("source").required(true).args(["tx_hash","file"])))]
struct TraceArgs {
    /// JSON configuration file (defaults to INTUS_CONFIG or user config)
    #[arg(long)]
    config: Option<PathBuf>,
    /// Select and verify network by name or numeric ID
    #[arg(long,value_parser=config::chain,requires="tx_hash")]
    chain: Option<u64>,
    /// Disable configured third-party ABI lookups
    #[arg(long, conflicts_with = "auto_abi")]
    no_auto_abi: bool,
    /// Disable configured storage-based proxy checks
    #[arg(long, conflicts_with = "resolve_proxy")]
    no_resolve_proxy: bool,
    /// Fetch symbol and decimals for live transfer calls too
    #[arg(long, requires = "tx_hash")]
    tokens: bool,
    /// Disable historical token metadata reads
    #[arg(long, conflicts_with = "tokens")]
    no_tokens: bool,
    /// Skip reading and writing the metadata cache
    #[arg(long)]
    no_cache: bool,
    /// Transaction to fetch using INTUS_RPC_URL
    tx_hash: Option<TxHash>,
    /// Read a call tree or RPC response from a file (- for stdin)
    #[arg(long)]
    file: Option<PathBuf>,
    /// HTTP(S) endpoint. Prefer INTUS_RPC_URL for private URLs
    #[arg(long, requires = "tx_hash")]
    rpc_url: Option<String>,
    /// Load ABI array or compiler artifact (repeatable)
    #[arg(long)]
    abi: Vec<PathBuf>,
    /// Print each decoded argument and return value in terminal output
    #[arg(short, long, conflicts_with = "summary")]
    verbose: bool,
    /// Show the failure path, diagnosis and counts without the full call tree
    #[arg(long)]
    summary: bool,
    #[command(flatten)]
    options: enrich::Options,
    #[command(flatten)]
    mapping: sourcemap::SourceOptions,
}

#[derive(Serialize, JsonSchema)]
struct Envelope {
    #[schemars(range(min = 1, max = 1))]
    schema_version: u8,
    #[serde(flatten)]
    result: Outcome,
}
#[derive(Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Outcome {
    Check {
        tx_hash: String,
    },
    Trace {
        report: Box<trace::Report>,
    },
    Error {
        code: String,
        message: String,
        retryable: bool,
    },
}

struct Failure {
    code: &'static str,
    message: &'static str,
    exit: u8,
}
type Result<T> = std::result::Result<T, Failure>;
fn fail(code: &'static str, message: &'static str, exit: u8) -> Failure {
    Failure {
        code,
        message,
        exit,
    }
}

fn run(command: Command) -> Result<Outcome> {
    match command {
        Command::Check { tx_hash } => Ok(Outcome::Check {
            tx_hash: tx_hash.to_string(),
        }),
        Command::Trace(args) => {
            let TraceArgs {
                config,
                chain,
                no_auto_abi,
                no_resolve_proxy,
                no_cache,
                tokens,
                no_tokens,
                tx_hash,
                file,
                rpc_url,
                abi,
                summary,
                verbose,
                mut options,
                mapping,
            } = *args;
            let mut cfg = config::Config::load(config)?;
            cfg.no_cache |= no_cache;
            let rpc_url = cfg.endpoint(rpc_url, chain);
            if tx_hash.is_some() {
                options.auto_abi |= cfg.auto_abi && !no_auto_abi;
                options.resolve_proxy |= cfg.resolve_proxy && !no_resolve_proxy;
            }
            if tx_hash.is_some() && rpc_url.is_none() {
                return Err(fail(
                    "invalid_endpoint",
                    "Set INTUS_RPC_URL or configure an HTTP(S) endpoint.",
                    2,
                ));
            }
            let expected = if let Some(id) = chain {
                let actual = enrich::chain_id(&rpc_url).ok_or(fail(
                    "chain_id_unavailable",
                    "Cannot verify the selected network.",
                    4,
                ))?;
                if actual != id {
                    return Err(fail(
                        "chain_mismatch",
                        "RPC chain ID differs from --chain.",
                        2,
                    ));
                }
                Some(id)
            } else {
                None
            };
            if options.auto_abi && file.is_some() && options.chain_id.is_none() {
                return Err(fail(
                    "missing_chain_id",
                    "Provide --chain-id when fetching ABIs for a file.",
                    2,
                ));
            }
            let mapper = mapping.load(tx_hash, rpc_url.clone())?;
            let mut decoder = decode::Decoder::load(abi)?;
            let mut frame = source::read(tx_hash, file, rpc_url.clone())?;
            options.chain_id = options.chain_id.or(expected);
            let mut meta = enrich::prepare(
                options,
                tx_hash,
                rpc_url.clone(),
                &mut frame,
                &mut decoder,
                &cfg,
            );
            if let Some(hash) = tx_hash
                && !no_tokens
            {
                token::enrich(
                    &mut frame,
                    hash,
                    &rpc_url,
                    &cfg,
                    tokens || cfg.tokens,
                    &mut meta,
                );
            }
            let mut report = trace::analyze(frame, tx_hash, &decoder, summary, meta, mapper);
            report.verbose = verbose;
            Ok(Outcome::Trace {
                report: Box::new(report),
            })
        }
        Command::Schema => unreachable!(),
    }
}

fn main() -> ExitCode {
    let json = std::env::args_os()
        .skip(1)
        .take_while(|s| s != "--")
        .any(|s| s == "--json");
    let mut args: Vec<_> = std::env::args_os().collect();
    if let Some(arg) = args.iter().skip(1).find(|a| *a != "--json")
        && ![
            "trace",
            "check",
            "schema",
            "help",
            "--help",
            "-h",
            "--version",
            "-V",
        ]
        .iter()
        .any(|s| arg == *s)
    {
        args.insert(1, "trace".into());
    }
    let result = match Cli::try_parse_from(args) {
        Ok(Cli {
            command: Command::Schema,
            ..
        }) => {
            println!("{}", schemars::schema_for!(Envelope).to_value());
            return ExitCode::SUCCESS;
        }
        Ok(cli) => run(cli.command),
        Err(e) if !json || !e.use_stderr() => e.exit(),
        Err(_) => Err(fail(
            "invalid_arguments",
            "Check the command, flags and 32-byte transaction hash. See intus --help.",
            2,
        )),
    };
    let (result, exit) = match result {
        Ok(r) => (r, 0),
        Err(e) => (
            Outcome::Error {
                code: e.code.into(),
                message: e.message.into(),
                retryable: e.exit == 3,
            },
            e.exit,
        ),
    };
    if json {
        println!(
            "{}",
            serde_json::to_string(&Envelope {
                schema_version: 1,
                result
            })
            .unwrap()
        );
    } else {
        match result {
            Outcome::Check { tx_hash } => println!("{tx_hash}"),
            Outcome::Trace { report } => report.print(),
            Outcome::Error { code, message, .. } => eprintln!("{code}: {message}"),
        }
    }
    ExitCode::from(exit)
}
