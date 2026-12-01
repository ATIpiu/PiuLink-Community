#[path = "../../../../../engines/rust/integration/portable/client_pacer.rs"]
mod client_pacer;

use client_pacer::*;
use std::ffi::c_void;

fn print_frame(frame: *mut c_void) {
    if !frame.is_null() {
        print!(" {}", frame as usize);
    }
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let stream_fps = args[1].parse().unwrap();
    let display_fps = args[2].parse().unwrap();
    let queue = pl_client_pacer_new();
    for period in [-1, 0, 1, 2, 3, 4, 8, 16, 20, 100] {
        print!(" {}", pl_client_pacer_wait_ms(period));
    }
    println!();
    let mut next = 0;
    unsafe {
        for action in args[4].chars() {
            match action {
                '+' => {
                    print!("+");
                    next += 1;
                    print_frame(pl_client_pacer_push(queue, next as *mut c_void));
                }
                '-' => {
                    print!("-");
                    print_frame(pl_client_pacer_pop(queue));
                }
                _ => {
                    let target = if args[3] == "vsync" {
                        pl_client_pacer_vsync_target(queue, stream_fps, display_fps)
                    } else {
                        pl_client_pacer_render_target(queue, stream_fps, args[3] == "no-buffer")
                    };
                    print!("={target}");
                    while pl_client_pacer_len(queue) > target {
                        print_frame(pl_client_pacer_pop(queue));
                    }
                }
            }
            println!(":{}", pl_client_pacer_len(queue));
        }
        print!("end");
        while pl_client_pacer_len(queue) != 0 {
            print_frame(pl_client_pacer_pop(queue));
        }
        println!();
        pl_client_pacer_free(queue);
    }
}
