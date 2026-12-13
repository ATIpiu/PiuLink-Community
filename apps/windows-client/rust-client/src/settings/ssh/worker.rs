use crate::ssh::{Directory, Error, Profile, Session, Store, TerminalEvent};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

#[derive(Clone, Copy)]
pub(super) enum Mode {
    Terminal,
    Files,
}

pub(super) enum Command {
    Input(Vec<u8>),
    Browse(String),
    Upload { source: PathBuf, remote: String },
    Download { remote: String, target: PathBuf },
}

pub(super) enum Notice {
    TerminalOpened,
    TerminalOutput(Vec<u8>),
    FilesOpened,
    Directory(Directory),
    Progress(u64),
    Transferred(u64),
    OperationFailed(Error),
    Finished(Result<(), Error>),
}

pub(super) struct Worker {
    pub commands: mpsc::Sender<Command>,
    pub notices: mpsc::Receiver<Notice>,
    stop: Arc<AtomicBool>,
}

impl Worker {
    pub fn start(store: Arc<Store>, profile: Profile, mode: Mode) -> Result<Self, Error> {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let (commands, incoming) = mpsc::channel(16);
        let (outgoing, notices) = mpsc::channel(16);
        thread::Builder::new()
            .name("piulink-ssh-session".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                if let Ok(runtime) = runtime {
                    runtime.block_on(async {
                        let result = run(store, profile, mode, incoming, &outgoing, &flag).await;
                        emit(&outgoing, Notice::Finished(result), &flag).await;
                    });
                } else {
                    let _ = outgoing.try_send(Notice::Finished(Err(Error::Connection)));
                }
            })
            .map_err(|_| Error::Connection)?;
        Ok(Self {
            commands,
            notices,
            stop,
        })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

async fn run(
    store: Arc<Store>,
    profile: Profile,
    mode: Mode,
    incoming: mpsc::Receiver<Command>,
    events: &mpsc::Sender<Notice>,
    stop: &AtomicBool,
) -> Result<(), Error> {
    let pinned = store.host_pin(&profile)?;
    let identity = store.device_identity()?;
    let session = Session::connect(&profile, pinned.as_ref(), &identity, stop).await?;
    let result = match mode {
        Mode::Terminal => terminal(&session, incoming, events, stop).await,
        Mode::Files => files(&session, incoming, events, stop).await,
    };
    let _ = tokio::time::timeout(
        Duration::from_secs(2),
        session.close(&AtomicBool::new(false)),
    )
    .await;
    result
}

async fn terminal(
    session: &Session,
    mut incoming: mpsc::Receiver<Command>,
    events: &mpsc::Sender<Notice>,
    stop: &AtomicBool,
) -> Result<(), Error> {
    let mut terminal = session.open_terminal(80, 24, stop).await?;
    if !emit(events, Notice::TerminalOpened, stop).await {
        return Err(Error::Cancelled);
    }
    loop {
        tokio::select! {
            action = incoming.recv() => match action {
                Some(Command::Input(bytes)) => terminal.send(&bytes, stop).await?,
                None => break,
                _ => {}
            },
            result = terminal.read(stop) => match result? {
                TerminalEvent::Output(bytes) | TerminalEvent::ErrorOutput(bytes) => {
                    for part in bytes.chunks(32 * 1024) {
                        if !emit(events, Notice::TerminalOutput(part.to_vec()), stop).await {
                            return Err(Error::Cancelled);
                        }
                    }
                }
                TerminalEvent::Exit(_) | TerminalEvent::Closed => break,
            }
        }
    }
    let _ = terminal.close(stop).await;
    Ok(())
}

async fn files(
    session: &Session,
    mut incoming: mpsc::Receiver<Command>,
    events: &mpsc::Sender<Notice>,
    stop: &AtomicBool,
) -> Result<(), Error> {
    let mut files = session.open_sftp(stop).await?;
    if !emit(events, Notice::FilesOpened, stop).await {
        let _ = files.close(stop).await;
        return Err(Error::Cancelled);
    }
    let initial = match session.list_directory(".", stop).await {
        Err(err) if is_session_fatal(&err) => {
            let _ = files.close(stop).await;
            return Err(err);
        }
        other => other,
    };
    if !emit(events, listing(initial), stop).await {
        let _ = files.close(stop).await;
        return Err(Error::Cancelled);
    }
    while let Some(action) = incoming.recv().await {
        let notice = match action {
            Command::Browse(path) => {
                let result = match session.list_directory(&path, stop).await {
                    Err(err) if is_session_fatal(&err) => {
                        let _ = files.close(stop).await;
                        return Err(err);
                    }
                    other => other,
                };
                listing(result)
            }
            Command::Upload { source, remote } => {
                let result = files
                    .upload_new(&source, &remote, stop, progress(events))
                    .await;
                if let Err(err) = &result {
                    if is_session_fatal(err) {
                        let _ = files.close(stop).await;
                        return Err(result.unwrap_err());
                    }
                    if matches!(err, Error::Sftp) {
                        match session.open_sftp(stop).await {
                            Ok(reopened) => {
                                let _ = files.close(stop).await;
                                files = reopened;
                            }
                            Err(session_err) => {
                                let _ = files.close(stop).await;
                                return Err(session_err);
                            }
                        }
                    }
                }
                transferred(result)
            }
            Command::Download { remote, target } => {
                let result = files
                    .download_new(&remote, &target, stop, progress(events))
                    .await;
                if let Err(err) = &result {
                    if is_session_fatal(err) {
                        let _ = files.close(stop).await;
                        return Err(result.unwrap_err());
                    }
                    if matches!(err, Error::Sftp) {
                        match session.open_sftp(stop).await {
                            Ok(reopened) => {
                                let _ = files.close(stop).await;
                                files = reopened;
                            }
                            Err(session_err) => {
                                let _ = files.close(stop).await;
                                return Err(session_err);
                            }
                        }
                    }
                }
                transferred(result)
            }
            Command::Input(_) => continue,
        };
        if !emit(events, notice, stop).await {
            let _ = files.close(stop).await;
            return Err(Error::Cancelled);
        }
    }
    let _ = files.close(stop).await;
    Ok(())
}

fn is_session_fatal(error: &Error) -> bool {
    matches!(
        error,
        Error::Cancelled | Error::Connection | Error::ChannelRejected | Error::TimedOut
    )
}

fn listing(result: Result<Directory, Error>) -> Notice {
    match result {
        Ok(directory) => Notice::Directory(directory),
        Err(error) => Notice::OperationFailed(error),
    }
}

fn transferred(result: Result<u64, Error>) -> Notice {
    match result {
        Ok(bytes) => Notice::Transferred(bytes),
        Err(error) => Notice::OperationFailed(error),
    }
}

fn progress(events: &mpsc::Sender<Notice>) -> impl FnMut(u64) + '_ {
    let mut last = Instant::now();
    move |bytes| {
        if last.elapsed() >= Duration::from_millis(180) {
            let _ = events.try_send(Notice::Progress(bytes));
            last = Instant::now();
        }
    }
}

async fn emit(events: &mpsc::Sender<Notice>, event: Notice, stop: &AtomicBool) -> bool {
    tokio::select! {
        biased;
        _ = async {
            while !stop.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
        } => false,
        result = events.send(event) => result.is_ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fatal_transport_errors_exit_files_loop_while_path_errors_stay_recoverable() {
        assert!(is_session_fatal(&Error::Connection));
        assert!(is_session_fatal(&Error::ChannelRejected));
        assert!(is_session_fatal(&Error::TimedOut));
        assert!(is_session_fatal(&Error::Cancelled));
        assert!(!is_session_fatal(&Error::InvalidPath));
        assert!(!is_session_fatal(&Error::DirectoryLimit));
        assert!(!is_session_fatal(&Error::Storage));
        assert!(!is_session_fatal(&Error::Sftp));
    }
}
