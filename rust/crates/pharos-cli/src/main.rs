//! Pharos Rust CLI (S1): `thread read` / `thread reply` / `grokbot serve`.
//!
//! Parity with Swift `pharos-mesh` Thread helpers documented in
//! `docs/agents/grokbot/threads/2026-11-10_protocol.md`.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use pharos_grokbot::{
    DISPLAY_NICK, GrokbotThreadBridge, MEMBER_ID, RuntimeClient, default_webhook_env_path,
};
use pharos_thread::{ThreadService, open_thread_db};

fn main() -> ExitCode {
    let mut args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        return usage("thread read|reply … | grokbot serve …");
    }
    let cmd = args.remove(0);
    match cmd.as_str() {
        "thread" => run_thread(args),
        "grokbot" => run_grokbot(args),
        "-h" | "--help" | "help" => {
            print_usage();
            ExitCode::SUCCESS
        }
        other => usage(&format!("unknown command: {other}")),
    }
}

fn run_thread(mut args: Vec<String>) -> ExitCode {
    if args.is_empty() {
        return usage(
            "thread read --thread ID [--since MESSAGE-ID] [--limit N] [--data-dir PATH] | \
             thread reply --thread ID --as grokbot --text-file ABSOLUTE-PATH \
             [--message MESSAGE-ID] [--data-dir PATH]",
        );
    }
    let sub = args.remove(0);
    let data_dir = match option_path("--data-dir", &args) {
        Ok(Some(p)) => {
            if !p.is_absolute() {
                return usage("--data-dir requires an absolute path");
            }
            p
        }
        Ok(None) => default_data_dir(),
        Err(e) => return usage(&e),
    };
    let store = match open_thread_db(&data_dir) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };

    match sub.as_str() {
        "read" => {
            let Some(thread) = option("--thread", &args).filter(|s| !s.is_empty()) else {
                return usage(
                    "thread read --thread ID [--since MESSAGE-ID] [--limit N] [--data-dir PATH]",
                );
            };
            let limit = option("--limit", &args)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(40);
            let since = option("--since", &args);
            match store.cli_read(&thread, Some(limit), since.as_deref()) {
                Ok(payload) => match serde_json::to_string_pretty(&payload) {
                    Ok(json) => {
                        println!("{json}");
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("error: {e}");
                        ExitCode::from(1)
                    }
                },
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::from(1)
                }
            }
        }
        "reply" => {
            let thread = option("--thread", &args).filter(|s| !s.is_empty());
            let as_member = option("--as", &args).filter(|s| !s.is_empty());
            let inline_text = option("--text", &args);
            let text_path = option("--text-file", &args);
            let (Some(thread), Some(as_member)) = (thread, as_member) else {
                return usage(
                    "thread reply --thread ID --as MEMBER (--text TEXT | --text-file ABSOLUTE-PATH) \
                     [--message MESSAGE-ID] [--base-url URL] [--token-env VAR] [--token-file PATH] [--data-dir PATH]",
                );
            };
            let text = match (inline_text, text_path) {
                (Some(t), None) => t.trim().to_string(),
                (None, Some(path)) => {
                    if !path.starts_with('/') {
                        return usage("--text-file requires an absolute path");
                    }
                    match fs::read_to_string(&path) {
                        Ok(t) => t.trim().to_string(),
                        Err(e) => {
                            eprintln!("error: read text-file: {e}");
                            return ExitCode::from(1);
                        }
                    }
                }
                _ => {
                    return usage(
                        "thread reply requires exactly one of --text or --text-file ABSOLUTE-PATH",
                    );
                }
            };
            if text.is_empty() {
                return usage("thread reply message text must be non-empty UTF-8");
            }
            let message = option("--message", &args).filter(|s| !s.is_empty());
            let effective_data_dir = option_path("--data-dir", &args)
                .ok()
                .flatten()
                .or_else(|| {
                    std::env::var("PHAROS_WEB_DATA_DIR")
                        .ok()
                        .filter(|s| !s.trim().is_empty())
                        .map(PathBuf::from)
                })
                .or_else(|| {
                    std::env::var("PHAROS_DATA_DIR")
                        .ok()
                        .filter(|s| !s.trim().is_empty())
                        .map(PathBuf::from)
                })
                .unwrap_or_else(default_data_dir);
            let safe_seg = |raw: &str| -> String {
                raw.chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@') {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect()
            };
            let base_url_opt = option("--base-url", &args)
                .or_else(|| std::env::var("PHAROS_BASE_URL").ok())
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    fs::read_to_string(effective_data_dir.join("public-base-url"))
                        .ok()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                });
            let token_file = option("--token-file", &args);
            let token_env = option("--token-env", &args);
            let member_token = if let Some(path) = token_file.as_deref() {
                match fs::read_to_string(path) {
                    Ok(t) => Some(t.trim().to_string()),
                    Err(e) => {
                        eprintln!("error: read token-file: {e}");
                        return ExitCode::from(1);
                    }
                }
            } else if let Some(var) = token_env.as_deref() {
                std::env::var(var).ok().map(|s| s.trim().to_string())
            } else {
                std::env::var("PHAROS_MEMBER_TOKEN")
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        let auto_path = effective_data_dir
                            .join("member-tokens")
                            .join(safe_seg(&thread))
                            .join(format!("{}.token", safe_seg(&as_member)));
                        fs::read_to_string(auto_path)
                            .ok()
                            .map(|s| s.trim().to_string())
                    })
            }
            .filter(|s| !s.is_empty());

            // Legacy local-SQLite fallback only for explicit `--as grokbot --data-dir ...`
            // without HTTP base URL or member token.
            let has_explicit_data_dir = option("--data-dir", &args).is_some();
            if as_member == MEMBER_ID
                && has_explicit_data_dir
                && base_url_opt.is_none()
                && member_token.is_none()
            {
                if let Err(e) = store.join(
                    &thread,
                    MEMBER_ID,
                    DISPLAY_NICK,
                    Some(pharos_grokbot::AGENT_KIND),
                ) {
                    eprintln!("error: {e}");
                    return ExitCode::from(1);
                }
                return match store.cli_reply(&thread, &as_member, &text, message.as_deref()) {
                    Ok(payload) => match serde_json::to_string(&payload) {
                        Ok(json) => {
                            println!("{json}");
                            ExitCode::SUCCESS
                        }
                        Err(e) => {
                            eprintln!("error: {e}");
                            ExitCode::from(1)
                        }
                    },
                    Err(e) => {
                        eprintln!("error: {e}");
                        ExitCode::from(1)
                    }
                };
            }

            let base_url = base_url_opt.unwrap_or_else(|| "http://127.0.0.1:18790".to_string());
            let url = format!(
                "{}/api/v1/threads/{}/reply",
                base_url.trim_end_matches('/'),
                thread
            );
            let mut req = ureq::post(&url).set("content-type", "application/json");
            if let Some(tok) = member_token.as_deref() {
                req = req.set("x-pharos-member-token", tok);
            }
            if let Ok(bearer) = std::env::var("PHAROS_API_TOKEN")
                && !bearer.trim().is_empty()
            {
                req = req.set("authorization", &format!("Bearer {}", bearer.trim()));
            }
            let idem = option("--idempotency-key", &args).filter(|s| !s.is_empty());
            let mut body = serde_json::json!({
                "asMember": as_member,
                "text": text,
            });
            if let Some(mid) = message {
                body["messageId"] = serde_json::json!(mid);
            }
            if let Some(k) = idem {
                body["idempotencyKey"] = serde_json::json!(k);
            }
            match req.send_json(body) {
                Ok(resp) => match resp.into_json::<serde_json::Value>() {
                    Ok(val) => {
                        println!("{val}");
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("error: decode response: {e}");
                        ExitCode::from(1)
                    }
                },
                Err(ureq::Error::Status(code, resp)) => {
                    let body = resp.into_string().unwrap_or_default();
                    eprintln!("error: HTTP {code}: {body}");
                    ExitCode::from(1)
                }
                Err(e) => {
                    eprintln!("error: request failed: {e}");
                    ExitCode::from(1)
                }
            }
        }
        "join" => {
            let thread = option("--thread", &args).filter(|s| !s.is_empty());
            let as_member = option("--as", &args).filter(|s| !s.is_empty());
            let (Some(thread), Some(as_member)) = (thread, as_member) else {
                return usage("thread join --thread ID --as MEMBER [--nick NICK] [--base-url URL]");
            };
            let base_url = option("--base-url", &args)
                .or_else(|| std::env::var("PHAROS_BASE_URL").ok())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "http://127.0.0.1:18790".to_string());
            let url = format!(
                "{}/api/v1/threads/{}/members/{}/join",
                base_url.trim_end_matches('/'),
                thread,
                as_member
            );
            let mut req = ureq::post(&url).set("content-type", "application/json");
            if let Ok(bearer) = std::env::var("PHAROS_API_TOKEN")
                && !bearer.trim().is_empty()
            {
                req = req.set("authorization", &format!("Bearer {}", bearer.trim()));
            }
            let body = match option("--nick", &args).filter(|s| !s.is_empty()) {
                Some(nick) => serde_json::json!({ "nick": nick }),
                None => serde_json::json!({}),
            };
            match req.send_json(body) {
                Ok(resp) => match resp.into_json::<serde_json::Value>() {
                    Ok(val) => {
                        println!("{val}");
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("error: decode response: {e}");
                        ExitCode::from(1)
                    }
                },
                Err(ureq::Error::Status(code, resp)) => {
                    let body = resp.into_string().unwrap_or_default();
                    eprintln!("error: HTTP {code}: {body}");
                    ExitCode::from(1)
                }
                Err(e) => {
                    eprintln!("error: request failed: {e}");
                    ExitCode::from(1)
                }
            }
        }
        _ => usage(
            "thread read --thread ID [--since MESSAGE-ID] [--limit N] [--data-dir PATH] | \
             thread join --thread ID --as MEMBER [--nick NICK] [--base-url URL] | \
             thread reply --thread ID --as MEMBER (--text TEXT | --text-file ABSOLUTE-PATH) \
             [--message MESSAGE-ID] [--base-url URL] [--token-env VAR] [--token-file PATH] [--data-dir PATH]",
        ),
    }
}

fn run_grokbot(mut args: Vec<String>) -> ExitCode {
    if args.first().map(String::as_str) != Some("serve") {
        return usage("grokbot serve [--data-dir PATH] [--host LABEL]");
    }
    args.remove(0);
    let data_dir = match option_path("--data-dir", &args) {
        Ok(Some(p)) => {
            if !p.is_absolute() {
                return usage("--data-dir requires an absolute path");
            }
            p
        }
        Ok(None) => default_data_dir(),
        Err(e) => return usage(&e),
    };
    let host = option("--host", &args)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(local_hostname);

    let store = match open_thread_db(&data_dir) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };

    let client = RuntimeClient::from_env_or(default_runtime_socket());
    let store_hist = Arc::clone(&store);
    let bridge = GrokbotThreadBridge::with_runtime_client(
        client,
        Box::new(move |room| {
            store_hist
                .history_for_bridge(room, 40)
                .map_err(|e| e.to_string())
        }),
        host.clone(),
        Some(default_webhook_env_path()),
    );

    if let Err(e) = bridge.ensure_registered() {
        eprintln!("error: {e}");
        return ExitCode::from(1);
    }
    println!("grokbot serving member={MEMBER_ID} nick={DISPLAY_NICK} host={host}");
    loop {
        if let Err(e) = bridge.poll() {
            eprintln!("grokbot poll: {e}");
        }
        thread::sleep(Duration::from_millis(750));
    }
}

fn default_data_dir() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
        .join("Library/Application Support/Pharos/Mesh")
}

fn default_runtime_socket() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
        .join("Library/Application Support/Pharos/Runtime/agent-runtime.sock")
}

fn option(name: &str, args: &[String]) -> Option<String> {
    args.windows(2).find_map(|w| {
        if w[0] == name {
            Some(w[1].clone())
        } else {
            None
        }
    })
}

fn option_path(name: &str, args: &[String]) -> Result<Option<PathBuf>, String> {
    match option(name, args) {
        Some(p) => Ok(Some(PathBuf::from(p))),
        None => Ok(None),
    }
}

fn usage(detail: &str) -> ExitCode {
    eprintln!("usage: pharos {detail}");
    ExitCode::from(2)
}

fn print_usage() {
    eprintln!(
        "pharos — Rust CLI (RFC-007 S1)\n\n\
         thread read --thread ID [--since MESSAGE-ID] [--limit N] [--data-dir PATH]\n\
         thread reply --thread ID --as grokbot --text-file ABSOLUTE-PATH \
[--message MESSAGE-ID] [--data-dir PATH]\n\
         grokbot serve [--data-dir PATH] [--host LABEL]"
    );
}

fn local_hostname() -> String {
    if let Ok(h) = env::var("HOSTNAME")
        && !h.is_empty()
    {
        return h;
    }
    if let Ok(h) = fs::read_to_string("/etc/hostname") {
        let h = h.trim();
        if !h.is_empty() {
            return h.to_string();
        }
    }
    "localhost".into()
}
