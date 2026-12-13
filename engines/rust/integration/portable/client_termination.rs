use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Condvar, LazyLock, Mutex,
};
use std::thread::{self, JoinHandle, ThreadId};

type Callback = unsafe extern "C" fn(i32);

struct State {
    callback: Option<Callback>,
    reason: Option<i32>,
    streaming: bool,
    worker: Option<JoinHandle<()>>,
    active_thread: Option<ThreadId>,
}

struct Termination {
    interrupted: AtomicBool,
    inner: Arc<(Mutex<State>, Condvar)>,
}

impl Termination {
    fn new() -> Self {
        Self {
            interrupted: AtomicBool::new(false),
            inner: Arc::new((
                Mutex::new(State {
                    callback: None,
                    reason: None,
                    streaming: false,
                    worker: None,
                    active_thread: None,
                }),
                Condvar::new(),
            )),
        }
    }

    fn arm(&self, callback: Callback) {
        let mut state = self.inner.0.lock().unwrap_or_else(|e| e.into_inner());
        debug_assert!(state.worker.is_none());
        state.callback = Some(callback);
        state.reason = None;
        state.streaming = false;
        self.interrupted.store(false, Ordering::Release);
    }

    fn signal(&self, reason: i32) -> bool {
        let mut state = self.inner.0.lock().unwrap_or_else(|e| e.into_inner());
        if self.interrupted() || state.worker.is_some() || state.active_thread.is_some() {
            return true;
        }
        let Some(callback) = state.callback else {
            return true;
        };
        let reason = *state.reason.get_or_insert(reason);
        let inner = Arc::clone(&self.inner);
        // A worker can enter LiStopConnection itself. Keep the lock until we
        // publish its handle and thread id so that a concurrent drain waits for completion.
        let worker = thread::Builder::new()
            .name("AsyncTerm".to_owned())
            .spawn(move || {
                struct ActiveGuard(Arc<(Mutex<State>, Condvar)>);
                impl Drop for ActiveGuard {
                    fn drop(&mut self) {
                        let mut s = self.0 .0.lock().unwrap_or_else(|e| e.into_inner());
                        s.active_thread = None;
                        self.0 .1.notify_all();
                    }
                }
                let _guard = ActiveGuard(inner);
                unsafe {
                    callback(reason);
                }
            });
        match worker {
            Ok(worker) => {
                state.active_thread = Some(worker.thread().id());
                state.worker = Some(worker);
                true
            }
            Err(error) => {
                eprintln!("Failed to spawn AsyncTerm termination thread: {error}");
                false
            }
        }
    }

    fn interrupted(&self) -> bool {
        self.interrupted.load(Ordering::Acquire)
    }

    fn interrupt(&self) {
        self.interrupted.store(true, Ordering::Release);
    }

    fn drain(&self) {
        let current_id = thread::current().id();
        let worker = {
            let mut state = self.inner.0.lock().unwrap_or_else(|e| e.into_inner());
            state.callback = None;
            state.streaming = false;
            state.worker.take()
        };
        // Joining ourselves would deadlock callers which stop from the
        // termination callback. Such a callback already owns its reason.
        if let Some(worker) = worker {
            if worker.thread().id() != current_id {
                let _ = worker.join();
                return;
            }
            return;
        }
        // If AsyncTerm already popped its own JoinHandle via self-drain,
        // other threads must still wait until AsyncTerm finishes callback(reason).
        let mut state = self.inner.0.lock().unwrap_or_else(|e| e.into_inner());
        while state.active_thread.is_some_and(|id| id != current_id) {
            state = self.inner.1.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn streaming(&self) {
        self.inner.0.lock().unwrap_or_else(|e| e.into_inner()).streaming = true;
    }

    fn can_quit_app(&self) -> bool {
        let state = self.inner.0.lock().unwrap_or_else(|e| e.into_inner());
        state.streaming && state.reason.unwrap_or(0) == 0
    }
}

static TERMINATION: LazyLock<Termination> = LazyLock::new(Termination::new);

#[no_mangle]
pub extern "C" fn pl_client_termination_arm(callback: Callback) {
    TERMINATION.arm(callback);
}

#[no_mangle]
pub extern "C" fn pl_client_termination_signal(reason: i32) -> bool {
    TERMINATION.signal(reason)
}

#[no_mangle]
pub extern "C" fn pl_client_termination_interrupted() -> bool {
    TERMINATION.interrupted()
}

#[no_mangle]
pub extern "C" fn pl_client_termination_interrupt() {
    TERMINATION.interrupt();
}

#[no_mangle]
pub extern "C" fn pl_client_termination_drain() {
    TERMINATION.drain();
}

#[no_mangle]
pub extern "C" fn pl_client_termination_streaming() {
    TERMINATION.streaming();
}

#[no_mangle]
pub extern "C" fn pl_client_termination_can_quit_app() -> bool {
    TERMINATION.can_quit_app()
}

// The native UI keeps its translations and maps these result categories to them.
#[no_mangle]
pub extern "C" fn pl_client_termination_classify(reason: i32) -> u8 {
    match reason {
        0 => 0,
        -100 => 1,
        -101 => 2,
        -102 | -103 => 3,
        -104 => 4,
        other if other.unsigned_abs() > 1000 => 6,
        _ => 5,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{self, Sender};
    use std::time::Duration;

    static RESULTS: Mutex<Vec<i32>> = Mutex::new(Vec::new());
    static SELF_STOP: LazyLock<Termination> = LazyLock::new(Termination::new);
    static SELF_FINISHED: Mutex<Option<Sender<i32>>> = Mutex::new(None);

    unsafe extern "C" fn log(reason: i32) {
        RESULTS.lock().unwrap().push(reason);
    }

    unsafe extern "C" fn stop_from_callback(reason: i32) {
        SELF_STOP.interrupt();
        SELF_STOP.drain();
        SELF_FINISHED
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send(reason)
            .unwrap();
    }

    #[test]
    fn concurrent_errors_are_delivered_once_before_rearming() {
        let termination = Termination::new();
        termination.arm(log);
        thread::scope(|scope| {
            for reason in 1..=32 {
                let termination = &termination;
                scope.spawn(move || assert!(termination.signal(-reason)));
            }
        });
        termination.streaming();
        assert!(
            !termination.can_quit_app(),
            "startup must not erase an early failure"
        );
        termination.interrupt();
        termination.drain();
        let first = RESULTS.lock().unwrap().clone();
        assert_eq!(first.len(), 1);
        assert!((-32..=-1).contains(&first[0]));

        termination.arm(log);
        termination.streaming();
        termination.interrupt();
        assert!(termination.can_quit_app());
        assert!(termination.signal(-100));
        termination.drain();
        assert_eq!(*RESULTS.lock().unwrap(), first);
        assert_eq!(pl_client_termination_classify(i32::MIN), 6);
    }

    #[test]
    fn callback_can_stop_without_joining_itself() {
        let (send, receive) = mpsc::channel();
        *SELF_FINISHED.lock().unwrap() = Some(send);
        SELF_STOP.arm(stop_from_callback);
        assert!(SELF_STOP.signal(-104));
        assert_eq!(receive.recv_timeout(Duration::from_secs(3)).unwrap(), -104);
        assert!(SELF_STOP.interrupted());
    }
}
