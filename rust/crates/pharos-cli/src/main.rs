//! HTTP-only Channel and true child Thread CLI; legacy queue commands fail closed.

use std::env;
use std::process::ExitCode;
mod agent_onboarding;
mod chat_commands;
mod hook;
mod human_commands;
mod node_audit;
mod node_connect;
mod node_onboarding;
mod node_policy;
#[cfg(feature = "daemon")]
mod node_store_commands;
mod node_worker;
mod owner_api;
mod pairing_commands;
mod session_commands;
mod tenant_commands;
mod tui_console;
mod tui_images;
mod tui_conversation;
mod tui_context;
mod tui_history_prepare;
mod tui_cloud_auth;
mod tui_local_node;
mod tui_local_view;
mod tui_session_options;
mod tui_machine;
mod tui_status;
mod tui_remote;
mod tui_style;
mod tui_layout;
mod tui_settings;
mod tui_input;
mod update_commands;
mod update_service;

fn main() -> ExitCode {
    #[cfg(windows)]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--internal-owned-child")) {
        run_owned_child();
    }
    #[cfg(feature = "daemon")]
    match pharos_daemon::daemon::run_guarded_child_if_requested() {
        Ok(true) => return ExitCode::SUCCESS,
        Ok(false) => {}
        Err(error) => {
            eprintln!("Pharos provider child: {error}");
            return ExitCode::FAILURE;
        }
    }
    let raw_args: Vec<String> = env::args().skip(1).collect();
    if raw_args.as_slice() == ["--internal-update-refresh"] {
        return update_commands::internal_refresh();
    }
    if raw_args.first().map(String::as_str) == Some("hook") {
        return hook::run(&raw_args[1..]);
    }
    if hook::is_retired_hook(&raw_args) {
        return hook::retired();
    }
    update_commands::maybe_notice(&raw_args);
    let mut args = raw_args;
    if args.is_empty() {
        return usage(
            "serve | pairing … | machine … | session … | channel … | thread … --channel PARENT",
        );
    }
    let cmd = args.remove(0);
    match cmd.as_str() {
        "--version" | "-V" if args.is_empty() => {
            println!("pharos {}", update_commands::display_version());
            ExitCode::SUCCESS
        }
        "serve" => run_serve(args),
        "tui" => tui_console::run(args),
        "channel" => chat_commands::run(false, args),
        "thread" => chat_commands::run(true, args),
        "machine" => session_commands::run(true, args),
        "session" => session_commands::run(false, args),
        "pairing" => pairing_commands::run(args),
        "identity" => tenant_commands::run(true, args),
        "node" => tenant_commands::run_node(args),
        #[cfg(feature = "daemon")]
        "sqlite-maintenance" => run_sqlite_maintenance(args),
        #[cfg(feature = "daemon")]
        "data-retention" => run_data_retention(args),
        "update" => update_commands::run(&args),
        "node-worker" => node_worker::run(args),
        "node-hitl-worker" => node_worker::hitl::run(args),
        "node-directory" => node_worker::directory::run(args),
        #[cfg(feature = "daemon")]
        "node-store" => node_store_commands::run(args),
        "project" => tenant_commands::run(false, args),
        "human-request" => human_commands::run(args),
        "grokbot" => run_grokbot(args),
        "-h" | "--help" | "help" => {
            print_usage();
            ExitCode::SUCCESS
        }
        other => usage(&format!("unknown command: {other}")),
    }
}

#[cfg(feature = "daemon")]
fn run_sqlite_maintenance(args: Vec<String>) -> ExitCode {
    let mut dry_run = false;
    let mut root: Option<std::path::PathBuf> = None;
    for arg in args {
        if arg == "--dry-run" { dry_run = true; }
        else if root.is_none() { root = Some(std::path::PathBuf::from(arg)); }
        else { eprintln!("usage: pharos sqlite-maintenance [DATA_DIR] [--dry-run]"); return ExitCode::from(2); }
    }
    let root = match root.map(Ok).unwrap_or_else(pharos_daemon::default_data_dir) {
        Ok(v) => v,
        Err(error) => { eprintln!("sqlite-maintenance: {error}"); return ExitCode::FAILURE; }
    };
    let databases = pharos_chat::sqlite_maintenance::find_databases(&root);
    if databases.is_empty() { println!("no SQLite databases under {}", root.display()); return ExitCode::SUCCESS; }
    for path in databases {
        if dry_run {
            match pharos_chat::sqlite_maintenance::stat_file(&path) {
                Ok(s) => println!("{} auto_vacuum={} pages={} free={}", path.display(), s.auto_vacuum, s.page_count, s.freelist),
                Err(error) => println!("{} unavailable: {error}", path.display()),
            }
        } else {
            let options = pharos_chat::sqlite_maintenance::Options {
                idle_before_convert: std::time::Duration::ZERO,
                convert_max: u64::MAX,
                ..Default::default()
            };
            match pharos_chat::sqlite_maintenance::maintain_file(&path, &options) {
                Ok(s) => println!("{} converted={} reclaimed_pages={} free={}{}", path.display(), s.converted, s.reclaimed_pages, s.freelist, s.skipped.map(|v| format!(" skipped={v}")).unwrap_or_default()),
                Err(error) => println!("{} skipped: {error}", path.display()),
            }
        }
    }
    ExitCode::SUCCESS
}

#[cfg(feature = "daemon")]
fn run_data_retention(args: Vec<String>) -> ExitCode {
    let mut dry_run = true;
    let mut root: Option<std::path::PathBuf> = None;
    let mut session_days = 30i64;
    let mut outbox_days = 180i64;
    let mut messages_days: Option<i64> = None;
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--apply" => dry_run = false,
            "--dry-run" => dry_run = true,
            "--session-days" => { session_days = iter.next().and_then(|v| v.parse().ok()).unwrap_or(0); if session_days < 1 { eprintln!("--session-days requires a positive number"); return ExitCode::from(2); } }
            "--outbox-days" => { outbox_days = iter.next().and_then(|v| v.parse().ok()).unwrap_or(0); if outbox_days < 1 { eprintln!("--outbox-days requires a positive number"); return ExitCode::from(2); } }
            "--messages-days" => { let days = iter.next().and_then(|v| v.parse().ok()).unwrap_or(0); if days < 1 { eprintln!("--messages-days requires a positive number"); return ExitCode::from(2); } messages_days = Some(days); }
            other if root.is_none() => root = Some(std::path::PathBuf::from(other)),
            _ => { eprintln!("usage: pharos data-retention [DATA_DIR] [--dry-run|--apply] [--session-days N] [--outbox-days N] [--messages-days N]"); return ExitCode::from(2); }
        }
    }
    let root = match root.map(Ok).unwrap_or_else(pharos_daemon::default_data_dir) {
        Ok(v) => v,
        Err(error) => { eprintln!("data-retention: {error}"); return ExitCode::FAILURE; }
    };
    let options = pharos_chat::retention::Options { session_days, outbox_days, messages_days, dry_run };
    let reports = pharos_chat::retention::retain_tree(&root, &options);
    let mut sessions = 0u64;
    let mut outbox = 0u64;
    let mut messages = 0u64;
    for report in &reports {
        sessions += report.sessions;
        outbox += report.outbox;
        messages += report.messages;
        if let Some(skipped) = &report.skipped {
            println!("{} skipped: {skipped}", report.path.display());
        } else if report.sessions > 0 || report.outbox > 0 {
            println!("{} sessions={} outbox={} messages={}", report.path.display(), report.sessions, report.outbox, report.messages);
        }
    }
    println!("retention {}: sessions={sessions} outbox={outbox} messages={messages}", if dry_run { "dry-run" } else { "applied" });
    ExitCode::SUCCESS
}

#[cfg(windows)]
fn run_owned_child() -> ! {
    use std::process::{Command, Stdio};
    let mut args = std::env::args_os().skip(2);
    let Some(gate) = args.next() else { std::process::exit(1) };
    let Some(program) = args.next() else { std::process::exit(1) };
    if let Err(error) = pharos_platform::owned_process::wait_for_gate(&gate) {
        let stage = if error.kind() == std::io::ErrorKind::TimedOut { "gate_timeout" } else { "gate" };
        eprintln!("owned-child stage={stage} os_error={}", error.raw_os_error().unwrap_or(0));
        std::process::exit(1);
    }
    let status = Command::new(program).args(args)
        .stdin(Stdio::inherit()).stdout(Stdio::inherit()).stderr(Stdio::inherit()).status();
    match status {
        Ok(status) => std::process::exit(status.code().unwrap_or(1)),
        Err(error) => {
            eprintln!("owned-child stage=spawn os_error={}", error.raw_os_error().unwrap_or(0));
            std::process::exit(1);
        }
    }
}

#[cfg(feature = "daemon")]
fn run_serve(args: Vec<String>) -> ExitCode {
    pharos_daemon::daemon::run_cli(args)
}

#[cfg(not(feature = "daemon"))]
fn run_serve(_args: Vec<String>) -> ExitCode {
    eprintln!("pharos serve is unavailable in this client-only build; use a daemon-enabled build");
    ExitCode::from(2)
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
    eprintln!("pharos tui [--base-url URL] [--origin ORIGIN] [--cookie-file ABS] [--tenant ID]");
    eprintln!(
        "pharos human-request list|create|decide --base-url URL --origin ORIGIN --cookie-file ABS --tenant ID --channel ID; create/decide: --body-file ABS or --stdin true and --idempotency-key KEY"
    );
    eprintln!("pharos hook -- <pharos CLI arguments>: silent, bounded best-effort invocation");
    eprintln!(
        "pharos --version (-V): installed release version; development builds use the component version"
    );
    eprintln!("pharos update [--check | --yes] [--to VERSION]: upgrade with confirmation; restores a verified idle Node service");
    #[cfg(feature = "daemon")]
    eprintln!(
        "pharos serve [--role combined|node] [--addr 127.0.0.1:18790] [--data-dir PATH | --node-data-dir PATH] [--session-adapter PROVIDER] [--owner-token-file PATH] [--disable-control]"
    );
    #[cfg(not(feature = "daemon"))]
    eprintln!("pharos serve: unavailable in this client-only build; use a daemon-enabled build");
    eprintln!("{}", session_commands::HELP);
    eprintln!("{}", pairing_commands::HELP);
    eprintln!("{}", tenant_commands::HELP);
    eprintln!(
        "pharos node enroll|status|reverify|revoke|connect --base-url URL --origin ORIGIN --tenant ID [options]; reverify requires --device-file OLD --node-dir PATH --out NEW"
    );
    eprintln!("    {}", node_connect::HELP);
    eprintln!(
        "pharos node agent check|preview [--json]: read-only provider integration observations"
    );
    eprintln!(
        "pharos node policy show|allow-root|revoke-root|enable|disable [--path ABS] [CAP|--capability CAP] [--policy-file ABS]"
    );
    eprintln!(
        "pharos node-directory grant|presence|publish|unpublish|revoke|import --device-file PATH --node-dir PATH [options]; run pharos node-directory --help for details"
    );
    eprintln!(
        "pharos node-hitl-worker --device-file PATH --grant-file PATH --owner-base URL --owner-token-file PATH --journal-dir PATH [--once]"
    );
    eprintln!(
        "pharos node-worker (removed; use node connect --grant-file PATH --journal-dir PATH)"
    );
    #[cfg(feature = "daemon")]
    eprintln!(
        "pharos node-store migrate-lifecycle|migrate-lifecycle-v2|migrate-lifecycle-v3|migrate-lifecycle-v4|migrate-approvals|migrate-questions --db ABSOLUTE --backup NEW_ABSOLUTE --confirm-stopped"
    );
    eprintln!(
        "pharos channel create|list|get|read|send|reply|join|leave --channel ID\npharos thread create|list --channel ID\npharos thread recent|read-all|summary|get|read|send|reply|join|leave --channel ID --thread ID\nUse private --owner-token-file / --token-file; join saves --token-out without printing it.\nLegacy grokbot serve is retired; Grokbot uses the same scoped chat reply commands."
    );
}

mod tui_stream;
mod tui_session_stream;
