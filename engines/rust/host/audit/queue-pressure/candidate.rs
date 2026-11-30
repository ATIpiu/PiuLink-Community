// Compiled by verify.py with the path below replaced by the production module.
mod video_control {
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum RateRequest {
        Manual(u32),
        Adaptive(bool),
    }
}
mod encoded_frame {
    use crate::video_control::RateRequest;
    use std::time::Duration;
    pub struct EncodedFrame {
        pub data: Vec<u8>,
        pub key: bool,
        pub recovered: bool,
        pub native_index: Option<u64>,
        pub skipped_before: u32,
        pub pts: Option<Duration>,
        pub rate_ack: Option<(RateRequest, u32)>,
        pub target_update: Option<u32>,
    }
}
#[path = "../../src/capture_queue.rs"]
mod capture_queue;

use capture_queue::{channel, Producer};
use encoded_frame::EncodedFrame;
use std::{
    env,
    sync::mpsc::{RecvTimeoutError, TryRecvError},
    thread,
    time::Duration,
};

fn frame(index: u64, key: bool, skipped_before: u32) -> EncodedFrame {
    EncodedFrame {
        data: vec![index as u8],
        key,
        recovered: false,
        native_index: Some(index),
        skipped_before,
        pts: None,
        rate_ack: None,
        target_update: None,
    }
}
fn send(producer: &Producer, index: u64, key: bool) {
    assert!(producer.push(frame(index, key, 0)));
}

fn main() {
    match env::args().nth(1).as_deref().unwrap() {
        "normal" => {
            let (tx, rx) = channel(4);
            send(&tx, 0, true);
            send(&tx, 1, false);
            send(&tx, 2, false);
            let ids = (0..3)
                .map(|_| rx.try_recv().unwrap().native_index.unwrap().to_string())
                .collect::<Vec<_>>();
            println!("items={}", ids.join(","));
        }
        "timeout-empty" => {
            let (_tx, rx) = channel(4);
            assert!(matches!(
                rx.recv_timeout(Duration::from_millis(5)),
                Err(RecvTimeoutError::Timeout)
            ));
            assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
            println!("timeout=1;peek=0");
        }
        "timeout-data" => {
            let (tx, rx) = channel(4);
            let writer = thread::spawn(move || {
                thread::sleep(Duration::from_millis(2));
                send(&tx, 41, true);
            });
            let value = rx
                .recv_timeout(Duration::from_millis(500))
                .unwrap()
                .native_index
                .unwrap();
            writer.join().unwrap();
            assert!(matches!(rx.try_recv(), Err(TryRecvError::Disconnected)));
            println!("value={value};peek=0");
        }
        "close-empty" => {
            let (tx, rx) = channel(4);
            drop(tx);
            assert!(matches!(
                rx.recv_timeout(Duration::from_millis(5)),
                Err(RecvTimeoutError::Disconnected)
            ));
            println!("closed=1");
        }
        "stop-empty" => {
            let (tx, rx) = channel(3);
            let consumer = thread::spawn(move || {
                assert!(matches!(
                    rx.recv_timeout(Duration::from_secs(1)),
                    Err(RecvTimeoutError::Disconnected)
                ));
                assert!(matches!(rx.try_recv(), Err(TryRecvError::Disconnected)));
            });
            thread::sleep(Duration::from_millis(5));
            drop(tx);
            consumer.join().unwrap();
            println!("result=0;running=0;peek=0");
        }
        "overflow-key" => {
            let (tx, rx) = channel(3);
            send(&tx, 0, true);
            send(&tx, 1, false);
            send(&tx, 2, false);
            send(&tx, 3, false);
            let request = rx.take_keyframe_request();
            send(&tx, 4, true);
            send(&tx, 5, false);
            let key = rx.try_recv().unwrap();
            let following = rx.try_recv().unwrap();
            println!(
                "request={};key={};gap={};after={};fifo={}",
                u8::from(request),
                key.native_index.unwrap(),
                key.skipped_before,
                following.native_index.unwrap(),
                u8::from(key.key && !following.key)
            );
        }
        "close-backlog" => {
            let (tx, rx) = channel(4);
            send(&tx, 0, true);
            send(&tx, 1, false);
            drop(tx);
            let first = rx
                .recv_timeout(Duration::from_millis(5))
                .unwrap()
                .native_index
                .unwrap();
            let second = rx
                .recv_timeout(Duration::from_millis(5))
                .unwrap()
                .native_index
                .unwrap();
            assert!(matches!(
                rx.recv_timeout(Duration::from_millis(5)),
                Err(RecvTimeoutError::Disconnected)
            ));
            println!("items={first},{second};closed=1");
        }
        other => panic!("unknown case {other}"),
    }
}
