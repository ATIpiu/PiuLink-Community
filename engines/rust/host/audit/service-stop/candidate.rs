include!("graceful.rs");

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let delay: i32 = args[2].parse().unwrap();
    let exited = await_graceful_exit(
        || {
            println!("signal");
            args[1] == "1"
        },
        |ms| {
            println!("wait {ms}");
            delay >= 0 && (delay as u32) <= ms
        },
    );
    if !exited { println!("force"); }
    println!("done");
}
