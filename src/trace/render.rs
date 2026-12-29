use super::{propagation::Link, *};
use std::{collections::HashMap, io::IsTerminal};
use unicode_width::UnicodeWidthChar;

fn safe(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}') {
                '�'
            } else {
                c
            }
        })
        .collect()
}
fn thousands(decimal: &str) -> String {
    let (integer, rest) = decimal.split_at(decimal.find('.').unwrap_or(decimal.len()));
    format!("{}{rest}", group(integer))
}
fn compact(s: &str) -> String {
    if s.starts_with("0x") && s.len() > 18 && s.is_ascii() {
        format!("{}…{}", &s[..8], &s[s.len() - 6..])
    } else {
        s.to_owned()
    }
}
pub(crate) fn group(raw: &str) -> String {
    let mut text = String::new();
    for (i, c) in raw.char_indices() {
        if i > 0 && (raw.len() - i).is_multiple_of(3) {
            text.push(',')
        }
        text.push(c)
    }
    text
}
fn call_label(function: Option<&str>, selector: Option<&str>, verbose: bool) -> String {
    match (function, selector) {
        (Some(f), _) if !verbose => format!(".{}()", f.split('(').next().unwrap_or(f)),
        (Some(f), _) | (None, Some(f)) => format!(".{f}"),
        _ => String::new(),
    }
}

impl Link {
    fn label(&self) -> String {
        match self {
            Self::MatchingRevertData => "matching bytes".into(),
            Self::WrappedRevertData {
                signature,
                command_index,
                ..
            } => {
                let name = signature.split('(').next().unwrap_or(signature);
                match command_index {
                    Some(index) => format!("{name} command {index}"),
                    None => name.into(),
                }
            }
        }
    }
}

struct Screen {
    color: bool,
    width: usize,
}
impl Screen {
    fn line(&self, style: &str, text: &str) {
        let mut line = String::new();
        let mut n = 0;
        for c in safe(text).chars() {
            n += c.width().unwrap_or(0);
            if n >= self.width {
                line.push('…');
                break;
            }
            line.push(c)
        }
        if self.color && !style.is_empty() {
            println!("\x1b[{style}m{line}\x1b[0m")
        } else {
            println!("{line}")
        }
    }
    fn failure_path(&self, path: &[Hop]) {
        self.section("Failure path");
        for hop in path {
            let target = hop
                .contract
                .clone()
                .or_else(|| hop.to.as_deref().map(compact))
                .unwrap_or_default();
            let name = call_label(hop.function.as_deref(), hop.selector.as_deref(), false);
            let label = match &hop.link {
                Some(link) => link.label(),
                None => "candidate".into(),
            };
            self.line(
                if hop.link.is_none() { "1;31" } else { "" },
                &format!("  {}  {}  {target}{name}  · {label}", hop.path, hop.op),
            );
        }
    }
    fn section(&self, name: &str) {
        println!();
        self.line("1;36", name)
    }
}
impl Report {
    pub fn print(&self) {
        let ui = Screen {
            color: std::io::stdout().is_terminal()
                && std::env::var_os("NO_COLOR").is_none()
                && std::env::var("TERM").as_deref() != Ok("dumb"),
            width: std::env::var("COLUMNS")
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(100)
                .clamp(32, 240),
        };
        let (style, status) = match self.status {
            Status::Success => ("1;32", "✓ Success"),
            Status::Reverted => ("1;31", "✗ Reverted"),
            Status::Failed => ("1;31", "✗ Failed"),
        };
        ui.line(
            "1;36",
            &format!(
                "intus   ·   {}",
                self.enrichment
                    .network
                    .as_deref()
                    .unwrap_or(if self.tx_hash.is_some() {
                        "Unknown network"
                    } else {
                        "Local trace"
                    })
            ),
        );
        ui.line(
            style,
            &format!(
                "{status}{}   ·   {} calls, {} failed",
                self.gas_used
                    .as_deref()
                    .map(|g| format!("   ·   {} gas", group(g)))
                    .unwrap_or_default(),
                self.frame_count,
                self.failed_count
            ),
        );
        if let Some(h) = &self.tx_hash {
            ui.line("2", &compact(h))
        }
        if let Some(rows) = &self.frames {
            ui.section("Trace");
            let mut last = HashMap::new();
            for row in rows {
                if let Some((parent, _)) = row.path.rsplit_once('.') {
                    last.insert(parent, row.path.as_str());
                }
            }
            let mut branches: Vec<&str> = Vec::new();
            for row in rows {
                branches.truncate(row.path.matches('.').count().saturating_sub(1));
                let mut prefix = branches.concat();
                if let Some((parent, _)) = row.path.rsplit_once('.') {
                    let end = last[parent] == row.path;
                    prefix.push_str(if end { "└─ " } else { "├─ " });
                    branches.push(if end { "   " } else { "│  " });
                }
                let mark = matches!(row.failure_role, Some(FailureRole::Candidate));
                let target = row
                    .token
                    .as_ref()
                    .map(|t| t.symbol.clone())
                    .or_else(|| row.contract.clone())
                    .unwrap_or_else(|| {
                        row.to
                            .as_deref()
                            .map(compact)
                            .unwrap_or_else(|| row.op.clone())
                    });
                let name = call_label(
                    row.function.as_deref(),
                    row.selector.as_deref(),
                    self.verbose,
                );
                let amount = match (&row.transfer_amount, &row.token) {
                    (Some(a), Some(t)) => format!("  {} {}", thousands(&a.formatted), t.symbol),
                    _ => String::new(),
                };
                let error = match row.failure_role {
                    Some(FailureRole::Candidate) => "  ✗ candidate",
                    Some(FailureRole::Propagated) => "  ✗ propagated",
                    Some(FailureRole::Handled) => "  ✗ handled",
                    Some(FailureRole::Uncertain) => "  ✗ uncertain",
                    None => "",
                };
                ui.line(
                    if mark { "1;31" } else { "" },
                    &format!("{prefix}{target}{name}{error}{amount}  {}", row.op),
                );
                let indent = branches.concat() + "   ";
                if matches!(row.failure_role, Some(FailureRole::Propagated))
                    && let Some(link @ Link::WrappedRevertData { .. }) = self
                        .diagnosis
                        .as_ref()
                        .and_then(|d| d.path.get(branches.len()))
                        .and_then(|hop| hop.link.as_ref())
                {
                    ui.line("2", &format!("{indent}↳ {}", link.label()));
                }
                if let Some(a) = &row.implementation {
                    ui.line("2", &format!("{indent}↳ implementation {}", compact(a)))
                }
                if !self.verbose {
                    continue;
                }
                for (label, values) in [("in", &row.arguments), ("out", &row.returns)] {
                    if let Some(args) = values {
                        for arg in args {
                            let value = arg
                                .value
                                .as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| arg.value.to_string());
                            ui.line(
                                "2",
                                &format!(
                                    "{indent}{label}  {}  {value}",
                                    if arg.name.is_empty() { "_" } else { &arg.name }
                                ),
                            );
                        }
                    }
                }
            }
        }
        if let Some(d) = &self.diagnosis {
            ui.section("Failure");
            let row = &d.frame;
            let evidence = match d.evidence {
                Evidence::WrappedRevertData => "wrapped revert bytes",
                Evidence::TopLevel => "top-level failure",
                Evidence::MatchingRevertData => "matching revert bytes",
                Evidence::AmbiguousChildren => "multiple matching children",
                Evidence::UnmatchedChildFailure => "child cause uncertain",
            };
            ui.line(
                "2",
                &format!("  Candidate {} · {evidence}", d.candidate_path),
            );
            ui.line(
                "",
                &format!(
                    "  {}  {}",
                    row.to.as_deref().unwrap_or("-"),
                    row.function.as_deref().unwrap_or(&row.op)
                ),
            );
            if let Some(decoded) = &row.decoded {
                let title = if decoded.signature == "Panic(uint256)" {
                    format!(
                        "Panic(0x{:x})",
                        decoded.arguments[0]
                            .as_str()
                            .and_then(|s| s.parse::<U256>().ok())
                            .unwrap_or_default()
                    )
                } else {
                    decoded.signature.clone()
                };
                ui.line("1;31", &format!("  {title}"));
                if let Some(a) = &d.amounts {
                    let (available, required, shortfall, unit) = match (&a.formatted, &row.token) {
                        (Some(v), Some(t)) => {
                            (&v.available, &v.required, &v.shortfall, t.symbol.as_str())
                        }
                        _ => (&a.available, &a.required, &a.shortfall, "raw units"),
                    };
                    if let Some(id) = &a.token_id {
                        ui.line("", &format!("  Token ID    {id}"));
                    } else if let Some(t) = &row.token {
                        ui.line("", &format!("  Token       {}  {}", t.symbol, t.address));
                    }
                    ui.line(
                        "",
                        &format!(
                            "  {:11} {}",
                            if a.role == "sender" {
                                "Sender"
                            } else {
                                "Spender"
                            },
                            a.account
                        ),
                    );
                    for (label, value) in [
                        ("Required", Some(required)),
                        ("Available", Some(available)),
                        ("Shortfall", shortfall.as_ref()),
                    ] {
                        if let Some(value) = value {
                            let (integer, rest) =
                                value.split_at(value.find('.').unwrap_or(value.len()));
                            ui.line(
                                if label == "Shortfall" { "1;31" } else { "" },
                                &format!("  {label:11} {}{rest} {unit}", group(integer)),
                            )
                        }
                    }
                } else if let Some(swap) = &d.swap_output {
                    ui.line(
                        "",
                        &format!("  Minimum     {} raw units", group(&swap.minimum)),
                    );
                    ui.line(
                        "",
                        &format!("  Actual      {} raw units", group(&swap.actual)),
                    );
                    if let Some(shortfall) = &swap.shortfall {
                        ui.line(
                            "1;31",
                            &format!("  Shortfall   {} raw units", group(shortfall)),
                        );
                    }
                } else if let Some(reason) = &decoded.reason {
                    ui.line("", &format!("  {reason}"))
                } else if !decoded.arguments.is_empty() {
                    ui.line(
                        "",
                        &format!("  {}", serde_json::Value::Array(decoded.arguments.clone())),
                    )
                }
            } else {
                ui.line(
                    "31",
                    &format!(
                        "  {}",
                        row.revert_reason
                            .as_ref()
                            .or(row.error.as_ref())
                            .map_or("Unknown failure", String::as_str)
                    ),
                );
                if let Some(data) = row.revert_data.as_deref().filter(|v| v.len() >= 10) {
                    ui.line("", &format!("  Undecoded revert selector  {}", &data[..10]));
                    ui.line("2", &format!("  Data  {data}"));
                }
            }
            if self.frames.is_none() && d.path.len() > 1 {
                ui.failure_path(&d.path);
            }
            if let Some(loc) = &d.location {
                ui.section("Source");
                ui.line(
                    "",
                    &format!(
                        "  {}:{}:{}  ·  {} at PC {}",
                        loc.file, loc.line, loc.column, loc.opcode, loc.pc
                    ),
                );
                use unicode_width::UnicodeWidthStr;
                let gutter = (loc.line + 2).to_string().len();
                for (n, original) in &loc.context {
                    let style = if *n == loc.line { "1" } else { "2" };
                    let text = safe(&original.replace('\t', "    "));
                    ui.line(style, &format!("  {n:gutter$} │ {text}"));
                    if *n == loc.line {
                        let width = |chars: usize| {
                            safe(
                                &original
                                    .chars()
                                    .take(chars)
                                    .collect::<String>()
                                    .replace('\t', "    "),
                            )
                            .width()
                        };
                        let start = width(loc.column - 1);
                        let end = if loc.end_line == *n {
                            width(loc.end_column - 1)
                        } else {
                            text.width()
                        };
                        if start + gutter + 6 < ui.width {
                            ui.line(
                                "1;31",
                                &format!(
                                    "  {} │ {}{}",
                                    " ".repeat(gutter),
                                    " ".repeat(start),
                                    "^".repeat(end.saturating_sub(start).clamp(1, ui.width))
                                ),
                            );
                        }
                    }
                }
            }
            ui.section("Next check");
            if matches!(
                d.evidence,
                Evidence::AmbiguousChildren | Evidence::UnmatchedChildFailure
            ) {
                ui.line(
                    "",
                    "  Compare failed children in the full trace. The cause is uncertain.",
                );
            }
            ui.line("", &format!("  {}", d.explanation.suggestion));
        }
        for w in &self.enrichment.warnings {
            eprintln!("warning {} {}", w.code, w.address.as_deref().unwrap_or(""))
        }
    }
}
