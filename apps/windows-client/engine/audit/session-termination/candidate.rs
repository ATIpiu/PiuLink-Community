#[path = "../../../../../engines/rust/integration/portable/client_termination.rs"]
mod termination;

use std::sync::Mutex;
use termination::*;

static DELIVERED: Mutex<Vec<i32>> = Mutex::new(Vec::new());

unsafe extern "C" fn callback(reason: i32) {
    DELIVERED.lock().unwrap().push(reason);
}

fn main() {
    let trace = std::env::args().nth(1).unwrap();
    let mut trace = trace.split_ascii_whitespace();
    while let Some(op) = trace.next() {
        match op {
            "a" => pl_client_termination_arm(callback),
            "s" => pl_client_termination_streaming(),
            "t" => assert!(pl_client_termination_signal(
                trace.next().unwrap().parse().unwrap()
            )),
            "i" => pl_client_termination_interrupt(),
            "q" => println!("quit {}", pl_client_termination_can_quit_app() as u8),
            "c" => println!(
                "class {}",
                pl_client_termination_classify(trace.next().unwrap().parse().unwrap())
            ),
            "d" => {
                pl_client_termination_interrupt();
                pl_client_termination_drain();
                for reason in DELIVERED.lock().unwrap().drain(..) {
                    println!("callback {reason}");
                }
            }
            _ => panic!("unknown operation: {op}"),
        }
    }
}
