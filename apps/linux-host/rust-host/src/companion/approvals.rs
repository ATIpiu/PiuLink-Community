use serde::{Deserialize, Serialize};
use std::sync::{Arc, Condvar, Mutex};
use uuid::Uuid;

/// Owner decision for a pending interactive device-access approval.
/// Permanent trust is intentionally NOT an approval option; trust can only be
/// toggled explicitly on Paired Devices when a host access password is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApprovalDecision {
    AllowOnce,
    Deny,
    CancelledByPassword,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingApprovalSummary {
    pub id: String,
    pub device_name: String,
    pub client_fingerprint: String,
    pub peer_ip: String,
    pub created_at_epoch_secs: u64,
}

struct PendingApprovalEntry {
    summary: PendingApprovalSummary,
    decision: Arc<(Mutex<Option<ApprovalDecision>>, Condvar)>,
}

#[derive(Clone, Default)]
pub struct PendingApprovalQueue {
    entries: Arc<Mutex<Vec<PendingApprovalEntry>>>,
}

impl PendingApprovalQueue {
    pub fn enqueue(
        &self,
        device_name: String,
        client_fingerprint: String,
        peer_ip: String,
    ) -> (String, Arc<(Mutex<Option<ApprovalDecision>>, Condvar)>) {
        let id = Uuid::new_v4().to_string();
        let cell = Arc::new((Mutex::new(None), Condvar::new()));
        let entry = PendingApprovalEntry {
            summary: PendingApprovalSummary {
                id: id.clone(),
                device_name,
                client_fingerprint,
                peer_ip,
                created_at_epoch_secs: crate::host_state::now_epoch_secs(),
            },
            decision: cell.clone(),
        };
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        guard.push(entry);
        (id, cell)
    }

    pub fn list(&self) -> Vec<PendingApprovalSummary> {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|e| e.summary.clone())
            .collect()
    }

    pub fn decide(&self, id: &str, decision: ApprovalDecision) -> bool {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let Some(pos) = guard.iter().position(|e| e.summary.id == id) else {
            return false;
        };
        let entry = guard.remove(pos);
        drop(guard);
        let (lock, cv) = &*entry.decision;
        let mut slot = lock.lock().unwrap_or_else(|e| e.into_inner());
        *slot = Some(decision);
        cv.notify_all();
        true
    }

    pub fn cancel_for_fingerprint(&self, client_fingerprint: &str) -> usize {
        let mut cancelled = Vec::new();
        {
            let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            let mut i = 0;
            while i < guard.len() {
                if guard[i]
                    .summary
                    .client_fingerprint
                    .eq_ignore_ascii_case(client_fingerprint)
                {
                    cancelled.push(guard.remove(i));
                } else {
                    i += 1;
                }
            }
        }
        let count = cancelled.len();
        for entry in cancelled {
            let (lock, cv) = &*entry.decision;
            let mut slot = lock.lock().unwrap_or_else(|e| e.into_inner());
            *slot = Some(ApprovalDecision::CancelledByPassword);
            cv.notify_all();
        }
        count
    }

    pub fn deny_for_fingerprint(&self, client_fingerprint: &str) -> usize {
        let mut denied = Vec::new();
        {
            let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            let mut i = 0;
            while i < guard.len() {
                if guard[i]
                    .summary
                    .client_fingerprint
                    .eq_ignore_ascii_case(client_fingerprint)
                {
                    denied.push(guard.remove(i));
                } else {
                    i += 1;
                }
            }
        }
        let count = denied.len();
        for entry in denied {
            let (lock, cv) = &*entry.decision;
            let mut slot = lock.lock().unwrap_or_else(|e| e.into_inner());
            *slot = Some(ApprovalDecision::Deny);
            cv.notify_all();
        }
        count
    }

    pub fn deny_all(&self) -> usize {
        let entries: Vec<PendingApprovalEntry> = {
            let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *guard)
        };
        let count = entries.len();
        for entry in entries {
            let (lock, cv) = &*entry.decision;
            let mut slot = lock.lock().unwrap_or_else(|e| e.into_inner());
            *slot = Some(ApprovalDecision::Deny);
            cv.notify_all();
        }
        count
    }

    pub fn remove(&self, id: &str) {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|e| e.summary.id != id);
    }

    pub fn notify_all_shutdown(&self) {
        let entries: Vec<PendingApprovalEntry> = {
            let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *guard)
        };
        for entry in entries {
            let (_, cv) = &*entry.decision;
            cv.notify_all();
        }
    }
}
