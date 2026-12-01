mod app_catalog;
mod app_id;
mod engine_config;
mod display_release;

// The catalog replay does not configure network listeners.
mod listener {
    pub struct Bind;
    impl Bind {
        pub fn configured(_: &str) -> anyhow::Result<Self> { unreachable!("unexpected listener setup") }
    }
}

// The catalog replay does not open Windows input devices.
mod input {
    pub struct Settings;

    impl Settings {
        pub fn read(_: &str) -> Self {
            Self
        }
    }
}

use anyhow::{Context, Result};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::PathBuf;

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let command = args.next();
    if matches!(command.as_deref(), Some("--crc" | "--crc-only")) {
        let data = hex::decode(args.next().context("missing hex input")?)?;
        let index = args.next().context("missing index")?.parse()?;
        if command.as_deref() == Some("--crc-only") {
            println!("{}", app_id::crc32(&data));
            return Ok(());
        }
        println!("{}", json!({"crc": app_id::crc32(&data), "ids": app_id::application_ids(&data, index)}));
        return Ok(());
    }
    let file = PathBuf::from(std::env::args_os().nth(1).context("missing fixture")?);
    let root = file.parent().unwrap();
    let Ok(catalog) = app_catalog::Catalog::open(root, root.into(), false) else {
        println!("\"invalid-config\"");
        return Ok(());
    };
    let apps = catalog.applications();
    let rows: Vec<_> = apps.iter().map(|app| json!({
        "name": app.name, "id": app.id, "png": hex::encode(Sha256::digest(catalog.artwork(Some(app.id)))),
        "prep": app.plan.prep.iter().map(|step| [&step.run,&step.undo]).collect::<Vec<_>>()
    })).collect();
    println!(
        "{}",
        json!({"stream_audio":catalog.stream_audio,"management": catalog.management().unwrap_or(json!("invalid")), "apps": rows})
    );
    Ok(())
}
