use std::{collections::VecDeque, fmt::Write, sync::Mutex, time::Instant};

const MAX_EVENTS: usize = 256;

// Exported diagnostics use fixed messages, without request data, client
// identities, paths, credentials, or unstructured process output.
#[derive(Clone, Copy)]
pub enum Event {
    AudioRecoveryFailed,
    UpnpUnavailable,
    DiscoveryUnavailable,
    ListenersReady,
    VideoEncoderReady,
    VideoEncoderUnavailable,
    SessionNegotiating,
    SessionNegotiated,
    FirstVideoFrameSent,
    SessionEnded,
    NegotiationEnded,
    SessionFailed,
}

impl Event {
    fn message(self) -> (&'static str, &'static str) {
        match self {
            Self::AudioRecoveryFailed => ("WARN", "Audio output recovery failed"),
            Self::UpnpUnavailable => ("WARN", "UPnP worker unavailable"),
            Self::DiscoveryUnavailable => ("WARN", "Windows discovery unavailable"),
            Self::ListenersReady => ("INFO", "Host listeners ready"),
            Self::VideoEncoderReady => ("INFO", "Video encoder available"),
            Self::VideoEncoderUnavailable => ("WARN", "Video encoder unavailable"),
            Self::SessionNegotiating => ("INFO", "RTSP negotiation started"),
            Self::SessionNegotiated => ("INFO", "RTSP negotiation accepted"),
            Self::FirstVideoFrameSent => ("INFO", "First video frame sent"),
            Self::SessionEnded => ("INFO", "Media session ended"),
            Self::NegotiationEnded => ("INFO", "Session ended before media negotiation"),
            Self::SessionFailed => ("WARN", "Session failed"),
        }
    }
}

pub struct Diagnostics {
    started: Instant,
    entries: Mutex<VecDeque<(u128, Event)>>,
}

impl Default for Diagnostics {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            entries: Mutex::new(VecDeque::with_capacity(MAX_EVENTS)),
        }
    }
}

impl Diagnostics {
    pub fn record(&self, event: Event) {
        self.record_at(event, || self.started.elapsed().as_millis());
    }

    fn record_at(&self, event: Event, elapsed_ms: impl FnOnce() -> u128) {
        let mut entries = self.entries.lock().unwrap();
        if entries.len() == MAX_EVENTS {
            entries.pop_front();
        }
        entries.push_back((elapsed_ms(), event));
    }

    pub fn snapshot(&self) -> String {
        let entries = self.entries.lock().unwrap();
        let mut text = String::with_capacity(entries.len() * 64);
        for (elapsed_ms, event) in entries.iter() {
            let (level, message) = event.message();
            writeln!(text, "[+{elapsed_ms} ms] {level} {message}").expect("writing to String");
        }
        text
    }
}
