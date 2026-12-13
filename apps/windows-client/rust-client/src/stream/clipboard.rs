use serde::{Deserialize, Serialize};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

use super::{
    display::{self, Lease},
    wait, PromptBridge,
};

const MAXIMUM_TEXT: usize = 32 * 1024;
const POLL: Duration = Duration::from_millis(300);
const REQUEST_TIME: Duration = Duration::from_secs(3);

#[derive(Default)]
struct Cursor {
    local: Option<u32>,
    remote: Option<u32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Request<'a> {
    session_id: &'a str,
    sequence: Option<u32>,
    text: Option<&'a str>,
}

#[derive(Deserialize)]
struct Snapshot {
    sequence: u32,
    text: Option<String>,
    applied: bool,
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        self.text.zeroize();
    }
}

pub(super) fn sync(lease: &Lease<'_>, prompts: &PromptBridge<'_>, cancel: &AtomicBool) {
    let mut cursor = Cursor::default();
    while !cancel.load(Ordering::Acquire) {
        match poll(&mut cursor, lease, prompts, cancel) {
            Ok(true) => {}
            Ok(false) => break,
            Err(()) if cancel.load(Ordering::Acquire) => break,
            Err(()) => {}
        }
        if wait(cancel, POLL).is_err() {
            break;
        }
    }
}

fn poll(
    cursor: &mut Cursor,
    lease: &Lease<'_>,
    prompts: &PromptBridge<'_>,
    cancel: &AtomicBool,
) -> Result<bool, ()> {
    let deadline = Some(Instant::now() + REQUEST_TIME);
    let status = prompts
        .ask("clipboard", "", "", "", None, None, cancel, deadline)
        .map_err(|_| ())?;
    let Some(current) = status.sequence else {
        return Ok(true);
    };
    let previous = *cursor.local.get_or_insert(current);
    let mut non_text = false;
    let mut pending = None;
    if cursor.remote.is_some() && current != previous {
        let mut snapshot = prompts
            .ask(
                "clipboard",
                "",
                "",
                "",
                Some(previous),
                None,
                cancel,
                deadline,
            )
            .map_err(|_| ())?;
        let Some(sequence) = snapshot.sequence else {
            return Ok(true);
        };
        if let Some(text) = snapshot
            .text
            .take()
            .map(Zeroizing::new)
            .filter(|text| valid(text))
        {
            pending = Some((sequence, text));
        } else if sequence != previous {
            cursor.local = Some(sequence);
            non_text = true;
        }
    }
    let request = Request {
        session_id: &lease.id,
        sequence: cursor.remote,
        text: pending.as_ref().map(|(_, value)| value.as_str()),
    };
    let response = display::post(
        lease,
        "/v1/displays/clipboard",
        &request,
        MAXIMUM_TEXT * 6 + 256,
        Instant::now() + REQUEST_TIME,
        Some(cancel),
    )
    .map_err(|_| ())?;
    if response.status == 404 {
        return Ok(false);
    }
    if !matches!(response.status, 200..=299) {
        return Ok(true);
    }
    let body = Zeroizing::new(response.body);
    let received: Snapshot = display::parse(&body).map_err(|_| ())?;
    apply_snapshot(
        cursor,
        pending.as_ref().map(|(sequence, _)| *sequence),
        non_text,
        &received,
        |text, local| {
            let result = prompts
                .ask(
                    "clipboard",
                    "",
                    "",
                    "",
                    local,
                    Some(text),
                    cancel,
                    Some(Instant::now() + REQUEST_TIME),
                )
                .map_err(|_| ())?;
            Ok((result.sequence, result.applied))
        },
    )
}

fn apply_snapshot(
    cursor: &mut Cursor,
    pending_sequence: Option<u32>,
    non_text: bool,
    received: &Snapshot,
    mut apply_remote: impl FnMut(&str, Option<u32>) -> Result<(Option<u32>, bool), ()>,
) -> Result<bool, ()> {
    if received.text.as_ref().is_some_and(|text| !valid(text))
        || (received.applied && (pending_sequence.is_none() || received.text.is_some()))
    {
        return Err(());
    }
    if let Some(sequence) = pending_sequence {
        if received.applied {
            cursor.local = Some(sequence);
        }
    } else if !non_text && cursor.remote.is_some_and(|last| last != received.sequence) {
        if let Some(text) = &received.text {
            let (Some(sequence), applied) = apply_remote(text, cursor.local)? else {
                return Ok(true);
            };
            if applied {
                cursor.local = Some(sequence);
            }
        }
    }
    cursor.remote = Some(received.sequence);
    Ok(true)
}

fn valid(text: &str) -> bool {
    !text.contains('\0') && text.encode_utf16().take(MAXIMUM_TEXT + 1).count() <= MAXIMUM_TEXT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simultaneous_copy_advances_remote_cursor_without_deadlocking() {
        let mut cursor = Cursor {
            local: Some(10),
            remote: Some(5),
        };
        let rejected = Snapshot {
            sequence: 6,
            text: Some("host-text".into()),
            applied: false,
        };
        let mut remote_applied = false;
        assert_eq!(
            apply_snapshot(&mut cursor, Some(11), false, &rejected, |_, _| {
                remote_applied = true;
                Ok((Some(12), true))
            }),
            Ok(true)
        );
        assert!(!remote_applied);
        assert_eq!(cursor.local, Some(10));
        assert_eq!(cursor.remote, Some(6));

        // Next poll retries local sequence 11 with updated remote sequence 6 and succeeds.
        let accepted = Snapshot {
            sequence: 7,
            text: None,
            applied: true,
        };
        assert_eq!(
            apply_snapshot(&mut cursor, Some(11), false, &accepted, |_, _| {
                remote_applied = true;
                Ok((Some(12), true))
            }),
            Ok(true)
        );
        assert_eq!(cursor.local, Some(11));
        assert_eq!(cursor.remote, Some(7));
    }

    #[test]
    fn client_to_host_copy_advances_remote_cursor_and_does_not_echo_overwrite() {
        let mut cursor = Cursor {
            local: Some(10),
            remote: Some(5),
        };
        let accepted = Snapshot {
            sequence: 6,
            text: None,
            applied: true,
        };
        assert_eq!(
            apply_snapshot(&mut cursor, Some(11), false, &accepted, |_, _| {
                panic!("must not apply remote when local upload succeeded");
            }),
            Ok(true)
        );
        assert_eq!(cursor.local, Some(11));
        assert_eq!(cursor.remote, Some(6));

        // Subsequent poll sees the same remote sequence 6 and must NOT echo-overwrite local clipboard.
        let echo = Snapshot {
            sequence: 6,
            text: Some("client-text".into()),
            applied: false,
        };
        let mut echoed = false;
        assert_eq!(
            apply_snapshot(&mut cursor, None, false, &echo, |_, _| {
                echoed = true;
                Ok((Some(12), true))
            }),
            Ok(true)
        );
        assert!(!echoed);
        assert_eq!(cursor.local, Some(11));
        assert_eq!(cursor.remote, Some(6));
    }

    #[test]
    fn remote_to_client_copy_applies_and_updates_both_cursors() {
        let mut cursor = Cursor {
            local: Some(10),
            remote: Some(5),
        };
        let remote = Snapshot {
            sequence: 6,
            text: Some("from-host".into()),
            applied: false,
        };
        let mut seen = None;
        assert_eq!(
            apply_snapshot(&mut cursor, None, false, &remote, |text, local| {
                seen = Some((text.to_owned(), local));
                Ok((Some(11), true))
            }),
            Ok(true)
        );
        assert_eq!(seen, Some(("from-host".into(), Some(10))));
        assert_eq!(cursor.local, Some(11));
        assert_eq!(cursor.remote, Some(6));
    }
}
