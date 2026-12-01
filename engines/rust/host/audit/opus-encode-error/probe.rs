use std::{
    env,
    process::{Command, ExitCode},
};

fn main() -> ExitCode {
    let case = env::args().skip(1).collect::<Vec<_>>().join(",");
    let test = Command::new(env!("OPUS_WORKER_TEST"))
        .args([
            "--exact",
            "audio::encode_error::real_opus_failure_stops_audio_worker",
            "--ignored",
            "--nocapture",
        ])
        .env("PIULINK_OPUS_REPLAY_CASE", case)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&test.stdout);
    if !test.status.success() {
        eprint!("{stdout}{}", String::from_utf8_lossy(&test.stderr));
        return ExitCode::FAILURE;
    }
    for line in stdout.lines() {
        if let Some(receipt) = line.strip_prefix("OPUS_TRACE ") {
            println!("{receipt}");
            return ExitCode::SUCCESS;
        }
    }
    ExitCode::FAILURE
}
