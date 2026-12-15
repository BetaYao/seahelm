//! seahelm-gateway: seahelm's network face (docs/seahelm-gateway-plan.md).
//! Web access — pairing, auth, WebSocket, the terminal relay — and the
//! Telegram adapter, as a client of seahelm-core. It is the only seahelm
//! component that listens on a network.
//!
//! Commands:
//!   serve              run in the foreground
//!   ensure             start detached unless one already answers
//!   status             print `gateway.status`
//!   pair               print the pairing code and where to enter it
//!   share <pane> [--hours N] [--to NAME]   mint a share link for one pane
//!   call METHOD [JSON] one `gateway.sock` call
//!   version

mod admin;
mod auth;
mod core;
mod gateway;
mod paths;
mod rpc;
mod screen;
mod store;
mod telegram;
mod voice;
mod web;

use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use serde_json::{json, Value};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        eprintln!("seahelm-gateway: {e:#}");
        std::process::exit(1);
    }
}

fn run(args: &[String]) -> Result<()> {
    let (cmd, rest) = args.split_first().map(|(c, r)| (c.as_str(), r)).unwrap_or(("serve", &[]));
    match cmd {
        "serve" => serve(),
        "ensure" => ensure(),
        "status" => print(admin_call("gateway.status", json!({}))?),
        "pair" => {
            let r = admin_call("pairing.code.get", json!({}))?;
            println!("Open {} and enter {}", r["pair_url"].as_str().unwrap_or(""), r["code"].as_str().unwrap_or(""));
            Ok(())
        }
        "share" => {
            let Some(pane) = rest.first() else { bail!("usage: share <pane session key> [--hours N] [--to NAME]") };
            let mut params = json!({"pane_session_key": pane, "lifetime_seconds": 86400.0});
            let mut i = 1;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--hours" => {
                        let h: f64 = rest.get(i + 1).and_then(|v| v.parse().ok()).ok_or_else(|| anyhow::anyhow!("--hours N"))?;
                        params["lifetime_seconds"] = if h > 0.0 { json!(h * 3600.0) } else { Value::Null };
                        i += 2;
                    }
                    "--to" => {
                        params["recipient"] = json!(rest.get(i + 1).cloned().unwrap_or_default());
                        i += 2;
                    }
                    other => bail!("unknown option {other}"),
                }
            }
            let r = admin_call("share.create", params)?;
            println!("{}", r["url"].as_str().unwrap_or(""));
            Ok(())
        }
        "call" => {
            let (method, rest) = rest.split_first().ok_or_else(|| anyhow::anyhow!("usage: call METHOD [JSON]"))?;
            let params: Value = match rest.first() {
                Some(j) => serde_json::from_str(j)?,
                None => json!({}),
            };
            print(admin_call(method, params)?)
        }
        // Write down a recording here, without the service: a check that the
        // model loads and the sound decodes. WAV (16-bit) or Ogg Opus.
        "transcribe" => {
            let usage = "usage: transcribe FILE [--language zh|en|auto] [--model NAME|PATH]";
            let file = rest.first().ok_or_else(|| anyhow::anyhow!(usage))?;
            let (mut language, mut model) = (None, store::VoiceConfig::default().model);
            let mut i = 1;
            while i < rest.len() {
                let v = rest.get(i + 1).cloned().ok_or_else(|| anyhow::anyhow!(usage))?;
                match rest[i].as_str() {
                    "--language" => language = Some(v).filter(|l| l != "auto"),
                    "--model" => model = v,
                    other => bail!("unknown option {other}"),
                }
                i += 2;
            }
            let path = match voice::model::find(&model) {
                Some(_) => voice::model::path_for(&model, None).map_err(anyhow::Error::msg)?,
                None => std::path::PathBuf::from(&model),
            };
            let bytes = std::fs::read(file)?;
            let audio = if bytes.starts_with(b"OggS") { voice::Audio::OggOpus(bytes) } else { voice::Audio::Wav(bytes) };
            let prompt = voice::prompt::initial_prompt(language.as_deref(), &[]);
            let started = Instant::now();
            let text = voice::listen(&path, audio, language.as_deref(), &prompt);
            voice::unload();
            let text = text.map_err(anyhow::Error::msg)?;
            println!("{}", voice::prompt::clean(&text, &prompt));
            eprintln!("({:.1}s)", started.elapsed().as_secs_f32());
            Ok(())
        }
        "version" => {
            println!("seahelm-gateway {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        other => bail!("unknown command {other}"),
    }
}

fn print(v: Value) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(&v)?);
    Ok(())
}

fn admin_call(method: &str, params: Value) -> Result<Value> {
    rpc::call(&paths::gateway_socket(), method, params, Duration::from_secs(30))?.map_err(|e| anyhow::anyhow!("{method}: {e}"))
}

fn serve() -> Result<()> {
    // A gateway started from inside a pane must not pass that pane's
    // identity on (it starts nothing today, but its children would).
    seahelmd::inherited::scrub();
    // Now, before an update can swap the file under this process.
    let _ = seahelmd::build_id::current();
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGTERM, libc::SIG_DFL);
        libc::signal(libc::SIGINT, libc::SIG_DFL);
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
    }
    let store = store::Store::open(&paths::gateway_dir())?;
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().thread_name("gateway").build()?;
    let core = core::Core::new(paths::core_socket());
    let gw = gateway::Gateway::new(core.clone(), store, rt.handle().clone());
    // Bind first: a second gateway stops here, before it touches the core.
    admin::spawn(gw.clone())?;
    core.start();
    eprintln!("seahelm-gateway {}: serving (pid {})", env!("CARGO_PKG_VERSION"), std::process::id());
    rt.block_on(async move {
        if let Err(e) = screen::spawn(gw.screen.clone()) {
            eprintln!("seahelm-gateway: screen: {e:#}");
        }
        tokio::spawn(screen_follows_config(gw.clone()));
        tokio::spawn(voice::follow_config(gw.clone()));
        tokio::spawn(gw.voice.clone().unload_when_idle());
        telegram::spawn(gw.clone());
        web::run(gw).await;
    });
    Ok(())
}

/// Turning remote control off ends every screen session at once.
async fn screen_follows_config(gw: std::sync::Arc<gateway::Gateway>) {
    let mut config = gw.config();
    loop {
        if !config.borrow_and_update().0.web.screen_control {
            gw.screen.stop_all();
        }
        if config.changed().await.is_err() {
            return;
        }
    }
}

fn ensure() -> Result<()> {
    let path = paths::gateway_socket();
    let ping = || matches!(rpc::call(&path, "gateway.ping", json!({}), Duration::from_secs(2)), Ok(Ok(_)));
    // A gateway from another build (the app was updated under it), or one
    // that holds the socket and answers nothing, gives way.
    let probe = || {
        use seahelmd::build_id::{Probe, Running};
        match rpc::call_with_server(&path, "gateway.ping", Duration::from_secs(2)) {
            Ok((r, peer)) => Probe::Answered(Running {
                build: r.get("build").and_then(serde_json::Value::as_str).map(str::to_string),
                pid: r.get("pid").and_then(serde_json::Value::as_u64).map(|p| p as u32).or(peer),
            }),
            Err(_) => match seahelmd::platform::Stream::connect(&path) {
                Ok(stream) => Probe::Silent(seahelmd::platform::server_pid(&stream)),
                Err(_) => Probe::Nothing,
            },
        }
    };
    if seahelmd::build_id::make_room("seahelm-gateway", probe) {
        return Ok(());
    }
    let exe = std::env::current_exe()?;
    let dir = paths::gateway_dir();
    std::fs::create_dir_all(&dir)?;
    let log = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("gateway.log"))?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("serve").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(log);
    seahelmd::platform::spawn_detached(&mut cmd)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if ping() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    bail!("seahelm-gateway did not start; see {}", dir.join("gateway.log").display())
}
