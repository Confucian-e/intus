use alloy::primitives::TxHash;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(version, about = "Inspect EVM transactions with Intus")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Validate and normalize a transaction hash locally
    Check { tx_hash: TxHash },
}

fn main() {
    match Cli::parse().command {
        Command::Check { tx_hash } => println!("{tx_hash}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_full_transaction_hash() {
        let hash = format!("0x{}", "ab".repeat(32));
        let cli = Cli::try_parse_from(["intus", "check", &hash]).unwrap();
        let Command::Check { tx_hash } = cli.command;
        assert_eq!(tx_hash.to_string(), hash);
    }

    #[test]
    fn rejects_truncated_hash() {
        assert!(Cli::try_parse_from(["intus", "check", "0x1234"]).is_err());
    }
}
