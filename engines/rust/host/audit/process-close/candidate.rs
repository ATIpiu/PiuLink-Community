use anyhow::{ensure, Context, Result};
use std::{env, fs, thread, time::{Duration, Instant}};

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let mode = args.next().unwrap();
    let timeout: u64 = args.next().unwrap().parse()?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos();
    let dir = env::temp_dir().join(format!("piulink-close-rs-{}-{stamp}", std::process::id()));
    fs::create_dir(&dir).context("create fixture directory")?;
    let window = env::current_exe()?.with_file_name("window.exe");
    let command = format!("\"{}\" {mode}", window.display());
    let child = app_process::Process::spawn(&command, dir.to_str().unwrap(), &env::vars().collect(), None, true)
        .context("start tracked fixture")?;
    let ready = dir.join("ready");
    let deadline = Instant::now() + Duration::from_secs(4);
    while !ready.exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    ensure!(ready.exists(), "fixture window did not start");
    child.close(Duration::from_secs(timeout));
    let exit_code = child.exit_code()?;
    let ended = exit_code.is_some() && !child.group_running()?;
    println!("{} {} {} {}", dir.join("requested").exists() as u8, dir.join("finished").exists() as u8,
             ended as u8, (exit_code == Some(0)) as u8);
    // The pre-fix driver can return before teardown; clean the fixture independently.
    let deadline = Instant::now() + Duration::from_secs(5);
    while child.exit_code()?.is_none() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    drop(child);
    for name in ["ready", "requested", "finished"] {
        if dir.join(name).exists() { fs::remove_file(dir.join(name)).context("remove fixture marker")?; }
    }
    fs::remove_dir(dir).context("remove fixture directory")?;
    ensure!(ended, "job did not finish");
    Ok(())
}
