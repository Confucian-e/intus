mod decode;
mod enrich;
mod proxy;
mod source;
mod sourcemap;
mod trace;

use alloy::primitives::TxHash;
use clap::{Parser, Subcommand};
use schemars::JsonSchema;
use serde::Serialize;
use std::{path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(version, about = "Inspect EVM transactions with Intus")]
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
    #[command(group(clap::ArgGroup::new("source").required(true).args(["tx_hash","file"])))]
    Trace {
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
        /// Omit individual frames, retaining diagnosis and counts
        #[arg(long)]
        summary: bool,
        #[command(flatten)]
        options: enrich::Options,
        #[command(flatten)]
        mapping: sourcemap::SourceOptions,
    },
    /// Print JSON Schema for --json responses
    Schema,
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
        Command::Trace {
            tx_hash,
            file,
            rpc_url,
            abi,
            summary,
            options,
            mapping,
        } => {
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
            let meta = enrich::prepare(options, tx_hash, rpc_url, &mut frame, &mut decoder.remote);
            let report = trace::analyze(frame, tx_hash, &decoder, summary, meta, mapper);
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
    let result = match Cli::try_parse() {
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
