use std::{collections::VecDeque, ffi::c_void, ptr};

// The pinned Windows client budgets four decoder surfaces per queue.
const MAX_QUEUED_FRAMES: usize = 4;
const VSYNC_SLACK_MS: i32 = 3;

pub struct PacerQueue {
    frames: VecDeque<*mut c_void>,
    history: VecDeque<usize>,
}

impl PacerQueue {
    fn new() -> Self {
        Self {
            frames: VecDeque::with_capacity(MAX_QUEUED_FRAMES),
            history: VecDeque::new(),
        }
    }

    fn advance_history(&mut self, fps: i32, low_watermark: usize) -> bool {
        let favorable = self.history.iter().any(|&depth| depth <= low_watermark);
        let window = (fps / 2).max(1) as usize;
        while self.history.len() >= window {
            self.history.pop_front();
        }
        self.history.push_back(self.frames.len());
        favorable
    }
}

// Qt serializes all operations with the existing frame queue mutex. The
// pointers are opaque to Rust and every dropped frame is returned to FFmpeg.
#[no_mangle]
pub extern "C" fn pl_client_pacer_new() -> *mut PacerQueue {
    Box::into_raw(Box::new(PacerQueue::new()))
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_pacer_free(queue: *mut PacerQueue) {
    drop(Box::from_raw(queue));
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_pacer_len(queue: *const PacerQueue) -> i32 {
    (*queue).frames.len() as i32
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_pacer_push(
    queue: *mut PacerQueue,
    frame: *mut c_void,
) -> *mut c_void {
    let queue = &mut *queue;
    let evicted = if queue.frames.len() == MAX_QUEUED_FRAMES {
        queue.frames.pop_front()
    } else {
        None
    };
    queue.frames.push_back(frame);
    evicted.unwrap_or(ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_pacer_pop(queue: *mut PacerQueue) -> *mut c_void {
    (*queue).frames.pop_front().unwrap_or(ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_pacer_vsync_target(
    queue: *mut PacerQueue,
    stream_fps: i32,
    display_fps: i32,
) -> i32 {
    if stream_fps >= display_fps && (*queue).advance_history(display_fps, 1) {
        3
    } else {
        1
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_pacer_render_target(
    queue: *mut PacerQueue,
    stream_fps: i32,
    no_buffering: bool,
) -> i32 {
    if no_buffering {
        1
    } else if (*queue).advance_history(stream_fps, 0) {
        2
    } else {
        0
    }
}

#[no_mangle]
pub extern "C" fn pl_client_pacer_wait_ms(until_vsync: i32) -> u32 {
    (until_vsync.max(VSYNC_SLACK_MS) - VSYNC_SLACK_MS) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_window_keeps_one_sample_at_one_fps() {
        let mut queue = PacerQueue::new();
        assert!(!queue.advance_history(1, 0));
        assert!(queue.advance_history(1, 0));
        assert_eq!(queue.history.len(), 1);
    }
}
