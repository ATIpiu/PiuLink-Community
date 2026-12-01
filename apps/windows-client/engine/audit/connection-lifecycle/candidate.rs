#[path = "../../../../../engines/rust/integration/portable/client_connection.rs"]
mod connection;

use connection::*;
use std::{ffi::c_void, ptr, str::FromStr};

struct Fixture {
    stage: i32,
    failure_stage: i32,
    rtsp_port: u16,
    fail_resolutions: i32,
    try_count: i32,
    route_mode: i32,
    nat64: bool,
    private: bool,
    ipv4: bool,
    packet_size: i32,
}

// The instrumented callbacks are synchronous and run on one thread.
static mut CURRENT: *mut Fixture = ptr::null_mut();

unsafe extern "C" fn resolve(context: *mut c_void, port: u16) -> i32 {
    println!("probe {port}");
    let fixture = context.cast::<Fixture>();
    (*fixture).try_count += 1;
    if (*fixture).try_count <= (*fixture).fail_resolutions {
        -53 - (*fixture).try_count
    } else {
        0
    }
}
unsafe extern "C" fn start(context: *mut c_void, stage: i32) -> i32 {
    let fixture = context.cast::<Fixture>();
    if stage == 2 {
        return pl_client_connection_resolve((*fixture).rtsp_port, resolve, sleep, context);
    }
    println!("start {stage}");
    if (*fixture).failure_stage == stage {
        -47
    } else {
        0
    }
}
unsafe extern "C" fn notify(stage: i32) {
    println!("notify {stage}");
}
unsafe extern "C" fn ready(stage: i32) {
    println!("ready {stage} {}", (*CURRENT).stage);
}
unsafe extern "C" fn failed(stage: i32, error: i32) {
    println!("failed {stage} {error} {}", (*CURRENT).stage);
}
unsafe extern "C" fn address_ready() {
    let fixture = CURRENT;
    if (*fixture).route_mode != 2 {
        return;
    }
    let cap =
        pl_client_connection_packet_cap((*fixture).nat64, (*fixture).private, (*fixture).ipv4);
    (*fixture).route_mode = i32::from(cap != 0);
    if cap != 0 {
        (*fixture).packet_size = cap;
    }
}
unsafe extern "C" fn mouse_move(x: i16, y: i16) -> i32 {
    println!("mouse {x} {y}");
    0
}
unsafe extern "C" fn sleep(ms: u32) {
    println!("sleep {ms}");
}
unsafe extern "C" fn connected() {
    println!("connected");
}
unsafe extern "C" fn stop(stage: i32) {
    println!("stop {stage}");
}

fn main() {
    let trace = std::env::args().nth(1).unwrap();
    let mut args = trace.split_ascii_whitespace();
    let count: usize = read(&mut args);
    let ops = ConnectionOps {
        start,
        starting: notify,
        complete: ready,
        failed,
        address_ready,
        mouse_move,
        sleep,
        connected,
    };
    for _ in 0..count {
        let mut fixture = Fixture {
            stage: 0,
            failure_stage: read(&mut args),
            rtsp_port: read(&mut args),
            fail_resolutions: read(&mut args),
            try_count: 0,
            route_mode: read(&mut args),
            nat64: read::<i32>(&mut args) != 0,
            private: read::<i32>(&mut args) != 0,
            ipv4: read::<i32>(&mut args) != 0,
            packet_size: 1392,
        };
        let ptr = &mut fixture as *mut Fixture;
        let stage = unsafe { ptr::addr_of_mut!((*ptr).stage) };
        let result = unsafe {
            CURRENT = ptr;
            pl_client_connection_start(stage, &ops, ptr.cast())
        };
        if result != 0 {
            println!("interrupt");
            unsafe { pl_client_connection_unwind(stage, stop) };
        }
        println!(
            "result {result} {} {} {}",
            fixture.stage, fixture.route_mode, fixture.packet_size
        );
        println!("interrupt");
        unsafe { pl_client_connection_unwind(stage, stop) };
        println!("closed {}", fixture.stage);
    }
}

fn read<T: FromStr>(fields: &mut std::str::SplitAsciiWhitespace<'_>) -> T {
    fields.next().unwrap().parse().ok().unwrap()
}
