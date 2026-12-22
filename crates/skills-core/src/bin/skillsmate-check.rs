//! `skillsmate-check [folder]`: the local security scan for CI.

use std::path::PathBuf;
use std::process::ExitCode;

use skills_core::check::check;
use skills_core::security::Rule;

const HELP: &str = "\
Reads every skill in a folder for risky content. Nothing is sent anywhere.

Usage: skillsmate-check [--allow <rule>]... [folder]    (default: the current folder)

--allow <rule>   Don't fail on this rule (the name in brackets); it is still shown

Exit code: 0 nothing serious, 1 a serious finding, 2 something couldn't be read";

fn main() -> ExitCode {
    let mut folder = None;
    let mut allowed = Vec::new();
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-h" | "--help") => {
                println!("{HELP}");
                return ExitCode::SUCCESS;
            }
            Some("-V" | "--version") => {
                println!("skillsmate-check {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            Some("--allow") => {
                let id = args.next().unwrap_or_default();
                let Some(rule) = Rule::ALL.into_iter().find(|r| id == r.id()) else {
                    let ids: Vec<&str> = Rule::ALL.iter().map(|r| r.id()).collect();
                    eprintln!("--allow needs one of: {}", ids.join(", "));
                    return ExitCode::from(2);
                };
                allowed.push(rule);
            }
            Some(flag) if flag.starts_with('-') => {
                eprintln!("{HELP}");
                return ExitCode::from(2);
            }
            _ if folder.is_none() => folder = Some(PathBuf::from(arg)),
            _ => {
                eprintln!("{HELP}");
                return ExitCode::from(2);
            }
        }
    }
    match check(&folder.unwrap_or_else(|| ".".into()), allowed) {
        Ok(report) => {
            print!("{}", report.text());
            ExitCode::from(report.exit_code())
        }
        Err(e) => {
            eprintln!("skillsmate-check: {e}");
            ExitCode::from(2)
        }
    }
}
