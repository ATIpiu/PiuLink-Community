use anyhow::{ensure, Context, Result};
use paired_clients::Change;
use serde_json::{json, Value};
use std::{collections::HashSet, env, fs};

mod paired_clients;

fn main() -> Result<()> {
    let path = env::args_os().nth(1).context("missing fixture")?;
    let mut state: Value = serde_json::from_slice(&fs::read(path)?)?;
    let original_ids: HashSet<String> = state["root"]["named_devices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| d["uuid"].as_str().map(str::to_owned))
        .collect();
    let migrated = paired_clients::migrate_legacy(&mut state)?;
    if let Some(changes) = state["changes"].as_array().cloned() {
        let mut trace = Vec::new();
        for item in changes {
            let change = match item[0].as_str().context("missing operation")? {
                "clear" => Change::Clear,
                "remove" => Change::Remove(item[1].as_str().context("missing pairing ID")?),
                "enable" => Change::Enable(
                    item[1].as_str().context("missing pairing ID")?,
                    item[2].as_bool().context("missing enabled value")?,
                ),
                _ => anyhow::bail!("unsupported operation"),
            };
            let result = paired_clients::change(&mut state, change)?;
            for cert in &result.revoked {
                ensure!(!paired_clients::authorized(&state, cert.as_ref())?);
            }
            state = serde_json::from_slice(&serde_json::to_vec(&state)?)?;
            trace.push(json!({"found":result.found,"named_certs":paired_clients::list(&state)?["named_certs"]}));
        }
        println!("{}", json!(trace));
        return Ok(());
    }
    let mut result = paired_clients::list(&state)?;
    // Verify persisted IDs, including on a second load with the input serialized to disk format.
    let mut reloaded: Value = serde_json::from_slice(&serde_json::to_vec(&state)?)?;
    ensure!(!paired_clients::migrate_legacy(&mut reloaded)? && reloaded == state);
    let mut generated = HashSet::new();
    for row in result["named_certs"].as_array_mut().unwrap() {
        let id = row["uuid"].as_str().unwrap();
        if !original_ids.contains(id) {
            ensure!(migrated && uuid::Uuid::parse_str(id)?.get_version_num() == 4);
            ensure!(generated.insert(id.to_owned()));
            row["uuid"] = format!("imported-{}", generated.len() - 1).into();
        }
    }
    println!("{}", result);
    Ok(())
}
