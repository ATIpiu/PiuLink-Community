use anyhow::{bail, Context, Result};
use std::{
    collections::HashSet,
    fs,
    path::PathBuf,
    sync::Mutex,
};
use windows::{
    core::{implement, Interface, Owned, Ref, HRESULT},
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
        Media::Audio::{
            ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation,
            IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl,
            IAudioClient, AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_PARAMS_0,
            AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
            PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
        },
        System::{
            Com::{
                BLOB, IAgileObject, IAgileObject_Impl,
                StructuredStorage::{
                    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
                },
            },
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            Threading::{CreateEventW, SetEvent, WaitForSingleObject},
            Variant::VT_BLOB,
        },
    },
};

fn config_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
        paths.push(
            PathBuf::from(dir)
                .join("PiuLink")
                .join("Host")
                .join("audio-exclude-processes.txt"),
        );
    }
    if let Some(dir) = std::env::var_os("PROGRAMDATA") {
        paths.push(
            PathBuf::from(dir)
                .join("PiuLink")
                .join("Host")
                .join("audio-exclude-processes.txt"),
        );
    }
    paths
}

fn parse_process_list(raw: &str) -> Vec<String> {
    let mut names = Vec::new();
    for token in raw.split([',', ';', '\n', '\r']) {
        let trimmed = token.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        let normalized = if lower.ends_with(".exe") {
            lower
        } else {
            format!("{lower}.exe")
        };
        if !names.contains(&normalized) {
            names.push(normalized);
        }
    }
    names
}

pub fn configured_excluded_processes() -> Vec<String> {
    if let Ok(env_val) = std::env::var("PIULINK_AUDIO_EXCLUDE_PROCESSES") {
        let parsed = parse_process_list(&env_val);
        if !parsed.is_empty() {
            return parsed;
        }
    }
    for path in config_paths() {
        if let Ok(text) = fs::read_to_string(&path) {
            let parsed = parse_process_list(&text);
            if !parsed.is_empty() {
                return parsed;
            }
        }
    }
    Vec::new()
}

/// Finds the root-most running PID whose executable name matches one of
/// `targets` (normalized lowercase with `.exe`). Picking a root-most process
/// ensures `PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE` excludes both
/// the main process and its child audio/renderer processes (e.g. QQ / Electron).
pub fn resolve_excluded_pid(targets: &[String]) -> Option<u32> {
    if targets.is_empty() {
        return None;
    }
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?;
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut matches: Vec<(u32, u32, usize)> = Vec::new();
    let mut ok = unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok();
    while ok {
        let len = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..len]).to_ascii_lowercase();
        if let Some(priority) = targets.iter().position(|target| target == &name) {
            matches.push((entry.th32ProcessID, entry.th32ParentProcessID, priority));
        }
        ok = unsafe { Process32NextW(snapshot, &mut entry) }.is_ok();
    }
    unsafe {
        let _ = CloseHandle(snapshot);
    }
    if matches.is_empty() {
        return None;
    }
    // Prefer the highest-priority target name, and among matching PIDs pick one
    // whose parent is not also in the matched set (the root of that process tree).
    let best_priority = matches.iter().map(|(_, _, p)| *p).min()?;
    let group: Vec<(u32, u32)> = matches
        .into_iter()
        .filter(|(_, _, p)| *p == best_priority)
        .map(|(pid, ppid, _)| (pid, ppid))
        .collect();
    let pids: HashSet<u32> = group.iter().map(|(pid, _)| *pid).collect();
    group
        .iter()
        .find(|(_, ppid)| !pids.contains(ppid))
        .or_else(|| group.first())
        .map(|(pid, _)| *pid)
}

#[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
struct CompletionHandler {
    event: HANDLE,
    result: Mutex<Option<Result<IAudioClient>>>,
}

unsafe impl Send for CompletionHandler {}
unsafe impl Sync for CompletionHandler {}

impl IAgileObject_Impl for CompletionHandler_Impl {}

#[allow(non_snake_case)]
impl IActivateAudioInterfaceCompletionHandler_Impl for CompletionHandler_Impl {
    fn ActivateCompleted(
        &self,
        operation: Ref<'_, IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let outcome = (|| -> Result<IAudioClient> {
            let op = operation
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("missing async audio operation"))?;
            let mut hr = HRESULT(0);
            let mut unknown = None;
            unsafe { op.GetActivateResult(&mut hr, &mut unknown) }
                .context("GetActivateResult")?;
            hr.ok().context("process loopback activation HRESULT")?;
            let unknown = unknown.ok_or_else(|| anyhow::anyhow!("null activated audio client"))?;
            unknown
                .cast::<IAudioClient>()
                .context("cast activated interface to IAudioClient")
        })();
        if let Ok(mut slot) = self.result.lock() {
            *slot = Some(outcome);
        }
        unsafe {
            let _ = SetEvent(self.event);
        }
        Ok(())
    }
}

/// Activates a Windows 10 2004+ / Windows 11 WASAPI process loopback client
/// that captures all system audio EXCEPT the target PID's process tree.
pub fn activate_excluding_pid(pid: u32) -> Result<IAudioClient> {
    let event = unsafe { Owned::new(CreateEventW(None, false, false, None)?) };
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    let prop = PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: std::mem::ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 {
                    blob: BLOB {
                        cbSize: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                        pBlobData: (&mut params as *mut AUDIOCLIENT_ACTIVATION_PARAMS).cast(),
                    },
                },
            }),
        },
    };
    let handler_impl = CompletionHandler {
        event: *event,
        result: Mutex::new(None),
    };
    let handler: IActivateAudioInterfaceCompletionHandler = handler_impl.into();
    let _op = unsafe {
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&prop),
            &handler,
        )
    }
    .context("ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK)")?;
    // Forget `prop` so PROPVARIANT's Drop does not call PropVariantClear on our stack pointer.
    std::mem::forget(prop);

    let wait = unsafe { WaitForSingleObject(*event, 3000) };
    if wait != WAIT_OBJECT_0 {
        bail!("timed out waiting for process loopback activation");
    }
    let impl_ref: &CompletionHandler =
        unsafe { windows::core::AsImpl::as_impl(&handler) };
    let outcome = impl_ref
        .result
        .lock()
        .map_err(|_| anyhow::anyhow!("completion lock poisoned"))?
        .take()
        .ok_or_else(|| anyhow::anyhow!("missing process loopback completion result"))?;
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_normalizes_process_exclusion_list() {
        let parsed = parse_process_list(" QQ, Discord.exe ; WeChat\n# comment\nqq.exe ");
        assert_eq!(parsed, vec!["qq.exe", "discord.exe", "wechat.exe"]);
    }
}
