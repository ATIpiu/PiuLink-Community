use crate::{encoded_frame::EncodedFrame, video_control::RateRequest};
use std::{
    collections::VecDeque,
    sync::{
        mpsc::{RecvTimeoutError, TryRecvError},
        Arc, Condvar, Mutex,
    },
    time::Duration,
};

#[derive(Default)]
struct Dropped {
    frames: u32,
    rate_ack: Option<(RateRequest, u32)>,
    target_update: Option<u32>,
}

impl Dropped {
    fn add(&mut self, frame: EncodedFrame) {
        self.frames = self
            .frames
            .saturating_add(frame.skipped_before)
            .saturating_add(1);
        self.rate_ack = frame.rate_ack.or(self.rate_ack);
        self.target_update = frame.target_update.or(self.target_update);
    }

    fn apply(self, frame: &mut EncodedFrame) {
        frame.skipped_before = frame.skipped_before.saturating_add(self.frames);
        frame.rate_ack = frame.rate_ack.or(self.rate_ack);
        frame.target_update = frame.target_update.or(self.target_update);
    }
}

struct Queue {
    frames: VecDeque<EncodedFrame>,
    retained_key: Option<EncodedFrame>,
    retain_key: bool,
    dropped: Dropped,
    waiting_for_key: bool,
    request_key: bool,
    producer_open: bool,
    receiver_open: bool,
}

impl Queue {
    fn pop(&mut self) -> Result<EncodedFrame, TryRecvError> {
        match self.frames.pop_front() {
            Some(frame) => Ok(frame),
            None if self.producer_open => Err(TryRecvError::Empty),
            None => Err(TryRecvError::Disconnected),
        }
    }
}

struct Shared {
    capacity: usize,
    queue: Mutex<Queue>,
    available: Condvar,
    #[cfg(windows)]
    wake: Mutex<Option<crate::windows_timer::WakeEvent>>,
}

pub(crate) struct Producer(Arc<Shared>);
pub(crate) struct Receiver(Arc<Shared>);

pub(crate) fn channel(capacity: usize) -> (Producer, Receiver) {
    assert!(capacity > 0);
    let shared = Arc::new(Shared {
        capacity,
        queue: Mutex::new(Queue {
            frames: VecDeque::with_capacity(capacity),
            retained_key: None,
            retain_key: false,
            dropped: Dropped::default(),
            waiting_for_key: true,
            request_key: false,
            producer_open: true,
            receiver_open: true,
        }),
        available: Condvar::new(),
        #[cfg(windows)]
        wake: Mutex::new(None),
    });
    (Producer(Arc::clone(&shared)), Receiver(shared))
}

impl Shared {
    #[cfg(windows)]
    fn signal_wake(&self) {
        if let Ok(guard) = self.wake.lock() {
            if let Some(wake) = guard.as_ref() {
                wake.signal();
            }
        }
    }
}

impl Producer {
    pub(crate) fn push(&self, mut frame: EncodedFrame) -> bool {
        let mut queue = self.0.queue.lock().unwrap();
        if !queue.receiver_open {
            return false;
        }
        if queue.frames.len() == self.0.capacity || frame.skipped_before != 0 {
            // A discarded access unit may be referenced by any later interframe.
            while let Some(stale) = queue.frames.pop_front() {
                if queue.retain_key && stale.key {
                    queue.dropped.frames = queue
                        .dropped
                        .frames
                        .saturating_add(stale.skipped_before)
                        .saturating_add(1);
                    queue.dropped.rate_ack = stale.rate_ack.or(queue.dropped.rate_ack);
                    queue.dropped.target_update =
                        stale.target_update.or(queue.dropped.target_update);
                    queue.retained_key = Some(stale);
                } else {
                    queue.dropped.add(stale);
                }
            }
            if !queue.waiting_for_key || frame.skipped_before != 0 {
                queue.request_key = true;
            }
            queue.waiting_for_key = true;
        }
        if queue.waiting_for_key && !frame.key {
            if queue.dropped.frames == 0 {
                queue.request_key = true;
            }
            queue.dropped.add(frame);
            return true;
        }
        std::mem::take(&mut queue.dropped).apply(&mut frame);
        if frame.key {
            queue.retained_key = None;
        }
        queue.waiting_for_key = false;
        queue.request_key = false;
        queue.frames.push_back(frame);
        drop(queue);
        self.0.available.notify_one();
        #[cfg(windows)]
        self.0.signal_wake();
        true
    }
}

impl Drop for Producer {
    fn drop(&mut self) {
        let mut queue = self
            .0
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        queue.producer_open = false;
        drop(queue);
        self.0.available.notify_one();
        #[cfg(windows)]
        self.0.signal_wake();
    }
}

impl Receiver {
    #[cfg(windows)]
    pub(crate) fn set_wake(&self, wake: Option<crate::windows_timer::WakeEvent>) {
        if let Ok(mut slot) = self.0.wake.lock() {
            *slot = wake;
        }
    }

    #[cfg(windows)]
    pub(crate) fn wake(&self) -> Option<crate::windows_timer::WakeEvent> {
        self.0.wake.lock().ok().and_then(|slot| slot.clone())
    }

    pub(crate) fn try_recv(&self) -> Result<EncodedFrame, TryRecvError> {
        self.0.queue.lock().unwrap().pop()
    }

    pub(crate) fn recv_timeout(&self, timeout: Duration) -> Result<EncodedFrame, RecvTimeoutError> {
        let queue = self.0.queue.lock().unwrap();
        let (mut queue, _) = self
            .0
            .available
            .wait_timeout_while(queue, timeout, |q| q.frames.is_empty() && q.producer_open)
            .unwrap();
        queue.pop().map_err(|error| match error {
            TryRecvError::Empty => RecvTimeoutError::Timeout,
            TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
        })
    }

    pub(crate) fn take_keyframe_request(&self) -> bool {
        std::mem::take(&mut self.0.queue.lock().unwrap().request_key)
    }

    pub(crate) fn set_retain_keyframe(&self, retain: bool) {
        let mut queue = self.0.queue.lock().unwrap();
        queue.retain_key = retain;
        if !retain {
            queue.retained_key = None;
        }
    }

    pub(crate) fn take_retained_keyframe(&self) -> Option<EncodedFrame> {
        let mut queue = self.0.queue.lock().unwrap();
        let key = queue.retained_key.take()?;
        queue.request_key = false;
        Some(key)
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        let mut queue = self
            .0
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        queue.receiver_open = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(index: u64, key: bool) -> EncodedFrame {
        EncodedFrame {
            native_index: Some(index),
            key,
            recovered: false,
            skipped_before: 0,
            rate_ack: None,
            target_update: None,
            pts: None,
            data: vec![0],
        }
    }

    #[test]
    fn overflow_drops_pending_references_and_preserves_latest_control_state() {
        let (producer, consumer) = channel(3);
        producer.push(frame(0, true));
        assert_eq!(consumer.try_recv().unwrap().native_index, Some(0));
        let request = RateRequest::Manual(5000);
        let mut rate = frame(1, false);
        rate.rate_ack = Some((request, 5000));
        producer.push(rate);
        producer.push(frame(2, false));
        producer.push(frame(3, false));
        producer.push(frame(4, false));
        assert!(matches!(consumer.try_recv(), Err(TryRecvError::Empty)));
        assert!(consumer.take_keyframe_request());
        let mut latest = frame(5, false);
        latest.target_update = Some(4500);
        producer.push(latest);
        assert!(!consumer.take_keyframe_request());
        let mut key = frame(6, true);
        key.target_update = Some(4900);
        producer.push(key);
        producer.push(frame(7, false));
        let key = consumer.try_recv().unwrap();
        assert!(key.key);
        assert_eq!(key.skipped_before, 5);
        assert_eq!(key.rate_ack, Some((request, 5000)));
        assert_eq!(key.target_update, Some(4900));
        assert_eq!(consumer.try_recv().unwrap().native_index, Some(7));
    }

    #[test]
    fn startup_and_oversized_access_units_require_a_new_keyframe() {
        let (producer, consumer) = channel(3);
        producer.push(frame(0, false));
        assert!(matches!(consumer.try_recv(), Err(TryRecvError::Empty)));
        producer.push(frame(1, true));
        assert!(!consumer.take_keyframe_request());
        assert_eq!(consumer.try_recv().unwrap().skipped_before, 1);
        let mut gap = frame(4, false);
        gap.skipped_before = 2;
        producer.push(gap);
        assert!(consumer.take_keyframe_request());
        producer.push(frame(5, true));
        assert_eq!(consumer.try_recv().unwrap().skipped_before, 3);
    }

    #[test]
    fn oversized_idr_skip_while_waiting_for_key_rearms_keyframe_request() {
        let (producer, consumer) = channel(2);
        producer.push(frame(0, true));
        assert_eq!(consumer.try_recv().unwrap().native_index, Some(0));
        // Overflow queue so waiting_for_key becomes true and first IDR is requested.
        producer.push(frame(1, false));
        producer.push(frame(2, false));
        producer.push(frame(3, false));
        assert!(consumer.take_keyframe_request());
        // Simulate an oversized IDR dropped by EncodedFrame::read (skipped_before = 1 on next P-frame).
        let mut after_oversized_idr = frame(5, false);
        after_oversized_idr.skipped_before = 1;
        producer.push(after_oversized_idr);
        assert!(
            consumer.take_keyframe_request(),
            "oversized IDR skip while waiting_for_key must re-arm keyframe request"
        );
    }

    #[test]
    fn pipe_close_wakes_waiters_and_drains_an_already_complete_gop() {
        let (producer, consumer) = channel(3);
        assert!(matches!(
            consumer.recv_timeout(Duration::ZERO),
            Err(RecvTimeoutError::Timeout)
        ));
        let writer = std::thread::spawn(move || {
            producer.push(frame(0, true));
            producer.push(frame(1, false));
        });
        assert!(consumer.recv_timeout(Duration::from_secs(1)).unwrap().key);
        writer.join().unwrap();
        assert_eq!(consumer.try_recv().unwrap().native_index, Some(1));
        assert!(matches!(
            consumer.recv_timeout(Duration::from_secs(1)),
            Err(RecvTimeoutError::Disconnected)
        ));
        let (producer, consumer) = channel(3);
        drop(consumer);
        assert!(!producer.push(frame(0, true)));
    }

    #[test]
    fn retain_keyframe_preserves_latest_unread_keyframe_across_overflow() {
        let (producer, consumer) = channel(2);
        consumer.set_retain_keyframe(true);
        producer.push(frame(0, true));
        producer.push(frame(1, false));
        producer.push(frame(2, false));
        assert!(matches!(consumer.try_recv(), Err(TryRecvError::Empty)));
        let retained = consumer.take_retained_keyframe().expect("retained keyframe");
        assert!(retained.key);
        assert_eq!(retained.native_index, Some(0));
        assert!(!consumer.take_keyframe_request());
        assert!(consumer.take_retained_keyframe().is_none());
    }
}
