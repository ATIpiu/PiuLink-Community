#[path = "../../src/process_state.rs"]
mod process_state;
#[path = "../../src/display_release.rs"]
#[allow(dead_code)]
mod display_release;
use process_state::{observe, ApplicationState::*};
use std::time::Duration;
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [flag, id, launched_name, _edited_name] = args.as_slice() {
        assert_eq!(flag, "--app-exit");
        let restore = display_release::reverts_at_app_exit(id.parse().unwrap(), launched_name);
        // ApplicationSession takes a FnOnce completion, so teardown cannot fire it twice.
        println!("{0} {0}", usize::from(restore));
        return;
    }
    let a: Vec<i32> = args.iter().map(|v| v.parse().unwrap()).collect();
    let state = observe(a[0]!=0, a[1]!=0, a[2]!=0, (a[3]>=0).then_some(a[3] as u32),
                        a[4]!=0, Duration::from_millis(a[5] as u64));
    println!("{}", match state { Running => "running 42", Detached => "detached 42", Exited => "exited 0" });
}
