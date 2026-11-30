#[path = "../../../../../engines/rust/integration/portable/client_decoder.rs"]
mod decoder;

use decoder::*;

fn main() {
    let trace = std::env::args().nth(1).unwrap();
    let mut fields = trace.split_ascii_whitespace();
    let state = pl_client_decoder_new();
    unsafe {
        pl_client_decoder_configure(state, 1280, 720);
        while let Some(op) = fields.next() {
            match op {
                "a" | "i" => {
                    let number = fields.next().unwrap().parse().unwrap();
                    let enqueue = fields.next().unwrap().parse().unwrap();
                    let pts = fields.next().unwrap().parse().unwrap();
                    let submitted = fields.next().unwrap() == "1";
                    let (accepted, first, missing) = observe(state, number, op == "i");
                    if accepted && submitted {
                        pl_client_decoder_submitted(state, number, enqueue, pts);
                    }
                    println!("input {} {} {missing}", accepted as u8, first as u8);
                }
                "d" => {
                    let mut output = std::mem::MaybeUninit::uninit();
                    assert!(pl_client_decoder_decoded(state, output.as_mut_ptr()));
                    let FrameTiming {
                        enqueue_ms,
                        presentation_ms,
                    } = output.assume_init();
                    println!("decoded {enqueue_ms} {presentation_ms}");
                }
                "p" => println!(
                    "pending {} {}",
                    pl_client_decoder_pending(state) as u8,
                    pl_client_decoder_front_number(state)
                ),
                "f" => println!("reset {}", pl_client_decoder_failed(state) as u8),
                "c" => pl_client_decoder_clear_pending(state),
                "s" | "r" => {
                    let width = fields.next().unwrap().parse().unwrap();
                    let height = fields.next().unwrap().parse().unwrap();
                    if op == "s" {
                        pl_client_decoder_configure(state, width, height);
                    } else {
                        let hardware = fields.next().unwrap() == "1";
                        let changed = pl_client_decoder_needs_resize(state, width, height);
                        println!("resize {}", (hardware && changed) as u8);
                    }
                }
                _ => panic!("unknown operation: {op}"),
            }
        }
        pl_client_decoder_free(state);
    }
}

unsafe fn observe(state: *mut DecoderState, number: u32, idr: bool) -> (bool, bool, u32) {
    let FrameArrival {
        accepted,
        first,
        missing,
    } = pl_client_decoder_observe(state, number, idr);
    (accepted, first, missing)
}
