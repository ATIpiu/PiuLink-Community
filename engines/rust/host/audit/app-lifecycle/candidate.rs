#[path = "../../src/process_state.rs"]
mod process_state;
use process_state::{observe, ApplicationState::*};
use std::time::Duration;
fn main() {
    let a: Vec<i32> = std::env::args().skip(1).map(|v| v.parse().unwrap()).collect();
    let state = observe(a[0]!=0, a[1]!=0, a[2]!=0, (a[3]>=0).then_some(a[3] as u32),
                        a[4]!=0, Duration::from_millis(a[5] as u64));
    println!("{}", match state { Running => "running 42", Detached => "detached 42", Exited => "exited 0" });
}
