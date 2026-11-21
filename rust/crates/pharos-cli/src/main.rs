//! HTTP-only Channel and true child Thread CLI; legacy queue commands fail closed.

use std::env;
use std::process::ExitCode;
mod chat_commands;
mod owner_api;
mod pairing_commands;
mod session_commands;

fn main() -> ExitCode {
    match pharos_web::daemon::run_guarded_child_if_requested() {
        Ok(true) => return ExitCode::SUCCESS,
        Ok(false) => {}
        Err(error) => {
            eprintln!("Pharos provider child: {error}");
            return ExitCode::FAILURE;
        }
    }
    let mut args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        return usage(
            "serve | pairing … | machine … | session … | channel … | thread … --channel PARENT",
        );
    }
    let cmd = args.remove(0);
    match cmd.as_str() {
        "--version" | "-V" if args.is_empty() => {
            println!("pharos {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        "serve" => pharos_web::daemon::run_cli(args),
        "channel" => chat_commands::run(false, args),
        "thread" => chat_commands::run(true, args),
        "machine" => session_commands::run(true, args),
        "session" => session_commands::run(false, args),
        "pairing" => pairing_commands::run(args),
        "grokbot" => run_grokbot(args),
        "-h" | "--help" | "help" => {
            print_usage();
            ExitCode::SUCCESS
        }
        other => usage(&format!("unknown command: {other}")),
    }
}

fn run_grokbot(_args: Vec<String>) -> ExitCode {
    usage(
        "grokbot serve used a retired native chat queue. Bind grokbot to a verified Session through the Channel/Thread API, then use channel reply --channel ID or thread reply --channel PARENT --thread CHILD with its scoped private token file. Human-proxy webhook wake transport is unsupported until integrated with the shared Sessions service.",
    )
}

fn default_data_dir() -> std::path::PathBuf {
    env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("/"))
        .join("Library/Application Support/Pharos")
}

fn usage(detail: &str) -> ExitCode {
    eprintln!("usage: pharos {detail}");
    ExitCode::from(2)
}

fn print_usage() {
    eprintln!(
        "pharos --version (-V): CLI component version; archive release/source identity is in MANIFEST.json"
    );
    eprintln!(
        "pharos serve [--addr 127.0.0.1:18790] [--data-dir PATH] [--session-adapter PROVIDER] [--owner-token-file PATH]"
    );
    eprintln!("{}", session_commands::HELP);
    eprintln!("{}", pairing_commands::HELP);
    eprintln!(
        "pharos channel create|list|get|read|send|reply|join|leave --channel ID\npharos thread create|list --channel ID\npharos thread recent|read-all|summary|get|read|send|reply|join|leave --channel ID --thread ID\nUse private --owner-token-file / --token-file; join saves --token-out without printing it.\nLegacy grokbot serve is retired; Grokbot uses the same scoped chat reply commands."
    );
}
