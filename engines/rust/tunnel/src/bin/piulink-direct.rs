use piulink_tunnel::{updates, Config, InputConfig, TunnelSession};
use serde::Serialize;
use serde_json::{json, Value};
use std::io::{self, BufRead, Read, Write};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

const MAX_CONFIG_BYTES: usize = 64 * 1024;

fn emit(value: &impl Serialize) -> Result<(), String> {
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, value).map_err(|error| error.to_string())?;
    output
        .write_all(b"\n")
        .and_then(|_| output.flush())
        .map_err(|error| error.to_string())
}

fn read_config() -> Result<InputConfig, String> {
    let mut line = Zeroizing::new(Vec::new());
    let count = io::stdin()
        .lock()
        .take((MAX_CONFIG_BYTES + 1) as u64)
        .read_until(b'\n', &mut line)
        .map_err(|_| "could not read tunnel configuration")?;
    if count == 0 || count > MAX_CONFIG_BYTES {
        return Err("missing or oversized tunnel configuration".into());
    }
    serde_json::from_slice(&line).map_err(|_| "invalid PiuLink tunnel configuration".into())
}

fn tunnel() -> Result<(), String> {
    let input = read_config()?;
    let closed = Arc::new(AtomicBool::new(false));
    let input_closed = closed.clone();
    std::thread::spawn(move || {
        let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
        input_closed.store(true, Ordering::Release);
    });

    let session = match TunnelSession::start(Config::from_input(input, false, 0), Some(&closed)) {
        Ok(session) => session,
        Err(_) if closed.load(Ordering::Acquire) => return Ok(()),
        Err(error) => return Err(error),
    };
    emit(&json!({
        "type": "ready",
        "peer": session.peer_address(),
        "fileTransferPort": session.file_transfer_local_port(),
        "reverseFileTransfer": session.supports_reverse_file_transfer(),
    }))?;
    let interval = Duration::from_secs(10);
    let mut next_stats = Instant::now() + interval;
    while session.alive() && !closed.load(Ordering::Acquire) {
        if Instant::now() >= next_stats {
            emit(&json!({ "type": "stats", "stats": session.stats() }))?;
            next_stats += interval;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if closed.load(Ordering::Acquire) {
        session.stop();
        return Ok(());
    }
    session.wait()
}

fn update(args: &[String]) -> Result<Value, String> {
    let result = match args {
        [action, channel, installed] if action == "check" => {
            serde_json::to_value(updates::check(channel, installed)?)
        }
        [action, channel, installed, cache, seed] if action == "prepare" => {
            serde_json::to_value(updates::prepare(channel, installed, cache, seed)?)
        }
        [action, channel, installed, cache, seed, version, hash] if action == "prepare-confirmed" => {
            serde_json::to_value(updates::prepare_confirmed(channel, installed, cache, seed, version, hash)?)
        }
        _ => return Err("usage: update check CHANNEL INSTALLED | update prepare CHANNEL INSTALLED CACHE BASE | update prepare-confirmed CHANNEL INSTALLED CACHE BASE VERSION SHA256".into()),
    };
    result.map_err(|error| error.to_string())
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let result = match args.as_slice() {
        [] => tunnel(),
        [command, rest @ ..] if command == "update" => update(rest).and_then(|value| emit(&value)),
        _ => Err("usage: piulink-direct [update ...]".into()),
    };
    if let Err(error) = result {
        let reason = if error.contains("timed out") || error.contains("timeout") {
            "timeout"
        } else if error.contains("no candidate pair") {
            "unreachable"
        } else {
            "unknown"
        };
        let _ = emit(&json!({ "type": "error", "reason": reason, "message": error }));
        std::process::exit(1);
    }
}
