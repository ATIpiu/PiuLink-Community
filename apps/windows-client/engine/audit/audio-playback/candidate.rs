#[path = "../../../../../engines/rust/integration/portable/client_audio.rs"]
mod audio;

use audio::*;
use std::{ffi::c_void, str::FromStr};

struct OutputDevice {
    stopped_after: u32,
    drain_after: u32,
    initial_bytes: u32,
    status_queries: u32,
    size_queries: u32,
    written: u32,
}

// Each trace runs on one thread. SDL's pending-data and delay functions also
// take no device context in the shipping application.
static mut BACKLOG: i32 = 0;
static mut PENDING_QUERIES: u32 = 0;
static mut ELAPSED: u32 = 0;

unsafe extern "C" fn pending_ms() -> i32 {
    PENDING_QUERIES += 1;
    BACKLOG
}

unsafe extern "C" fn stopped(device: *mut c_void) -> bool {
    let device = &mut *device.cast::<OutputDevice>();
    device.status_queries += 1;
    ELAPSED >= device.stopped_after
}

unsafe extern "C" fn queued_bytes(device: *mut c_void) -> u32 {
    let device = &mut *device.cast::<OutputDevice>();
    device.size_queries += 1;
    if ELAPSED >= device.drain_after {
        0
    } else {
        device.initial_bytes
    }
}

unsafe extern "C" fn delay_ms(delay: u32) {
    ELAPSED += delay;
}

unsafe extern "C" fn enqueue(device: *mut c_void, bytes: u32) {
    (*device.cast::<OutputDevice>()).written = bytes;
}

const OPS: SdlAudioOps = SdlAudioOps {
    pending_ms,
    stopped,
    queued_bytes,
    delay_ms,
    enqueue,
};

fn main() {
    let trace = std::env::args().nth(1).unwrap();
    let mut fields = trace.split_ascii_whitespace();
    let mut audio = AudioRecovery::default();
    while let Some(op) = fields.next() {
        match op {
            "b" => {
                let mut tick: u32 = read(&mut fields);
                let step = read(&mut fields);
                let count: u32 = read(&mut fields);
                let muted = fields.next().unwrap() == "1";
                for _ in 0..count {
                    let sample = pl_client_audio_begin(&mut audio, tick, muted);
                    let retry = sample.play && pl_client_audio_should_retry(&audio);
                    println!(
                        "sample {} {} {} {}",
                        sample.set_priority as u8,
                        sample.play as u8,
                        sample.drop_ended as u8,
                        retry as u8
                    );
                    tick = tick.wrapping_add(step);
                }
            }
            "r" => {
                let start = read(&mut fields);
                let stop = read(&mut fields);
                pl_client_audio_reinitialized(&mut audio, start, stop);
            }
            "q" => unsafe {
                let packet = read(&mut fields);
                let bytes = read(&mut fields);
                BACKLOG = read(&mut fields);
                PENDING_QUERIES = 0;
                ELAPSED = 0;
                let mut device = OutputDevice {
                    initial_bytes: read(&mut fields),
                    stopped_after: read::<i32>(&mut fields) as u32,
                    drain_after: read::<i32>(&mut fields) as u32,
                    status_queries: 0,
                    size_queries: 0,
                    written: 0,
                };
                let ok = pl_client_audio_sdl_submit(
                    &OPS,
                    (&mut device as *mut OutputDevice).cast(),
                    packet,
                    bytes,
                );
                println!(
                    "queue {} {} {} {} {} {}",
                    ok as u8,
                    { PENDING_QUERIES },
                    device.status_queries,
                    device.size_queries,
                    { ELAPSED },
                    device.written
                );
            },
            _ => panic!("unknown operation: {op}"),
        }
    }
}

fn read<T: FromStr>(fields: &mut std::str::SplitAsciiWhitespace<'_>) -> T {
    fields.next().unwrap().parse().ok().unwrap()
}
