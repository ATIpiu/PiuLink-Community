#[path = "../../../../../engines/rust/integration/portable/client_soundio.rs"]
mod soundio;

use soundio::*;
use std::{ffi::c_void, ptr, str::FromStr};

struct Output {
    channels: usize,
    chunk: i32,
    fail_begin: i32,
    fail_end: i32,
    begin_calls: i32,
    end_calls: i32,
    written: usize,
    capacity: usize,
    data: Vec<u8>,
    areas: [SoundIoChannelArea; 24],
}

unsafe extern "C" fn begin(
    out: *mut c_void,
    areas: *mut *mut SoundIoChannelArea,
    frames: *mut i32,
) -> bool {
    let out = &mut *out.cast::<Output>();
    out.begin_calls += 1;
    if out.fail_begin == out.begin_calls {
        return false;
    }
    *frames = (*frames).min(out.chunk);
    out.capacity = *frames as usize * out.channels * 4;
    out.data.resize(out.written + out.capacity, 0);
    for (channel, area) in out.areas[..out.channels].iter_mut().enumerate() {
        *area = SoundIoChannelArea {
            ptr: out.data.as_mut_ptr().add(out.written + channel * 4),
            step: out.channels as i32 * 4,
        };
    }
    *areas = out.areas.as_mut_ptr();
    true
}

unsafe extern "C" fn end(out: *mut c_void) -> bool {
    let out = &mut *out.cast::<Output>();
    out.end_calls += 1;
    out.written += out.capacity;
    out.fail_end != out.end_calls
}

fn main() {
    let trace = std::env::args().nth(1).unwrap();
    let mut trace = trace.split_ascii_whitespace();
    if trace.next().unwrap() == "p" {
        let duration = pl_client_soundio_duration(read(&mut trace), read(&mut trace));
        let packets = pl_client_soundio_buffer_packets(duration, read::<i32>(&mut trace) == 0);
        let bytes =
            pl_client_soundio_buffer_bytes(read(&mut trace), read(&mut trace), read(&mut trace));
        println!("{} {packets} {bytes}", (duration * 1e6).round() as u64);
        return;
    }
    let channels = read(&mut trace);
    let duration: i32 = read(&mut trace);
    let minimum = read(&mut trace);
    let maximum = read(&mut trace);
    let filled = read(&mut trace);
    let chunk = read(&mut trace);
    let fail_begin = read(&mut trace);
    let fail_end = read(&mut trace);
    let outputs = read(&mut trace);
    let ids: Vec<i32> = (0..outputs).map(|_| read(&mut trace)).collect();
    let sources: Vec<i32> = ids
        .iter()
        .map(|&id| pl_client_soundio_source_channel(id, channels))
        .collect();
    let ring: Vec<u8> = (0..filled * channels * 4)
        .map(|i| ((i * 31 + 17) % 251) as u8)
        .collect();
    let mut out = Output {
        channels: outputs,
        chunk,
        fail_begin,
        fail_end,
        begin_calls: 0,
        end_calls: 0,
        written: 0,
        capacity: 0,
        data: Vec::new(),
        areas: std::array::from_fn(|_| SoundIoChannelArea {
            ptr: ptr::null_mut(),
            step: 0,
        }),
    };
    let buffer = SoundIoBuffer {
        data: ring.as_ptr(),
        sources: sources.as_ptr(),
        filled_frames: filled,
        min_frames: minimum,
        max_frames: maximum,
        source_channels: channels,
        output_channels: outputs as i32,
        sample_bytes: 4,
        rate: 1000,
        packet_duration: f64::from(duration) / 1000.0,
    };
    let ops = SoundIoOps { begin, end };
    let score = unsafe { pl_client_soundio_score(ids.as_ptr(), outputs, channels) };
    let consumed =
        unsafe { pl_client_soundio_write(&buffer, &ops, (&mut out as *mut Output).cast()) };
    let hash = out
        .data
        .iter()
        .fold(14695981039346656037u64, |hash, &byte| {
            (hash ^ u64::from(byte)).wrapping_mul(1099511628211)
        });
    println!(
        "{score} {consumed} {} {} {} {hash}",
        out.begin_calls, out.end_calls, out.written
    );
}

fn read<T: FromStr>(fields: &mut std::str::SplitAsciiWhitespace<'_>) -> T {
    fields.next().unwrap().parse().ok().unwrap()
}
