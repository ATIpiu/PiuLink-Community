//! Exercise the production panic hook in disposable child processes. The parent
//! reads each preallocated slot only after the child has exited.
use piulink_telemetry::{init_crash_slot, install_panic_hook, recover_last_crash};
use std::process::Command;

#[test]
fn crash_slot_survives_process_exit_at_utf8_boundaries() {
    const ENV: &str = "PIULINK_TEST_CRASH_SLOT_CASE";
    let cases = [
        ("完整的末尾中文".to_owned(), "完整的末尾中文".to_owned()),
        ("A".repeat(765) + "终", "A".repeat(765) + "终"),
        ("B".repeat(764) + "🙂", "B".repeat(764) + "🙂"),
        ("C".repeat(766) + "终", "C".repeat(766)),
        ("D".repeat(765) + "🙂", "D".repeat(765)),
    ];
    if let Some(index) = std::env::var_os(ENV) {
        let index = index.to_str().unwrap().parse::<usize>().unwrap();
        init_crash_slot(&std::env::current_dir().unwrap()).unwrap();
        install_panic_hook();
        panic!("{}", cases[index].0);
    }
    let dir = std::env::temp_dir().join(format!(
        "piulink-crash-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    for (index, (_, expected)) in cases.iter().enumerate() {
        let child = Command::new(std::env::current_exe().unwrap())
            .current_dir(&dir)
            .env(ENV, index.to_string())
            .args([
                "--exact",
                "crash_slot_survives_process_exit_at_utf8_boundaries",
                "--nocapture",
            ])
            .output()
            .unwrap();
        assert!(!child.status.success());
        let recovered = recover_last_crash(&dir).expect("slot missing after child exit");
        assert_eq!(&recovered.payload, expected, "case {index}");
        assert!(
            recover_last_crash(&dir).is_none(),
            "slot must be consumed only once"
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}
