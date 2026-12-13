use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicI64, Ordering},
        Arc, Mutex,
    },
};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

use uuid::Uuid;

const MAX_PROMISE_ENTRIES: usize = 65_536;
const MAX_PROMISE_DEPTH: usize = 64;
const MAX_PROMISE_FILE_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const MAX_PROMISE_TOTAL_BYTES: u64 = 16 * 1024 * 1024 * 1024;

use super::{
    record_virtual_clipboard_sequence, sanitize_virtual_relative_path, RangeReader,
    VirtualFileDescriptor, VirtualFileError, VirtualFileStream, DEFAULT_CHUNK_BYTES,
    WIN_VIRTUAL_CLIPBOARD_ORIGIN_FORMAT,
};

/// macOS `NSPasteboardTypeFileURL` standard UTI (`public.file-url`).
pub const MAC_PASTEBOARD_FILE_URL_UTI: &str = "public.file-url";

/// nspasteboard.org transient marker preventing clipboard managers from eagerly triggering downloads.
pub const MAC_PASTEBOARD_TRANSIENT_UTI: &str = "org.nspasteboard.TransientType";

/// PiuLink self-loopback origin marker UTI.
pub const MAC_PASTEBOARD_ORIGIN_UTI: &str = WIN_VIRTUAL_CLIPBOARD_ORIGIN_FORMAT;

/// A single node in a macOS `NSPasteboard` lazy promise directory tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasteboardPromiseTreeEntry {
    /// Sanitized `/`-separated relative path under the offer root.
    pub relative_path: String,
    /// `true` for directory nodes (including empty directories).
    pub is_dir: bool,
    /// Declared file byte length (always `0` for directories).
    pub size_bytes: u64,
    /// Optional last-modified timestamp (Unix seconds).
    pub modified_unix_secs: Option<u64>,
    /// Corresponding `RangeReader` file index (`None` for directories).
    pub source_file_index: Option<usize>,
}

struct CachedOfferState {
    offer_id: u64,
    top_names: Vec<String>,
    entries: Vec<PasteboardPromiseTreeEntry>,
    reader: Arc<dyn RangeReader>,
    staged_top_paths: Option<Vec<PathBuf>>,
    offer_dir: PathBuf,
}

/// Cross-platform lazy promise staging cache and `changeCount` self-loopback coordinator.
pub struct PasteboardPromiseStageCache {
    stage_root: PathBuf,
    own_change_count: AtomicI64,
    cancelled: Arc<AtomicBool>,
    active: Mutex<Option<CachedOfferState>>,
    fulfill_lock: Mutex<()>,
}

impl PasteboardPromiseStageCache {
    pub fn new(stage_root: PathBuf) -> Self {
        Self {
            stage_root,
            own_change_count: AtomicI64::new(-1),
            cancelled: Arc::new(AtomicBool::new(false)),
            active: Mutex::new(None),
            fulfill_lock: Mutex::new(()),
        }
    }

    /// Returns the required pasteboard UTI triple for every promised `NSPasteboardItem`.
    pub fn declared_pasteboard_types() -> [&'static str; 3] {
        [
            MAC_PASTEBOARD_FILE_URL_UTI,
            MAC_PASTEBOARD_TRANSIENT_UTI,
            MAC_PASTEBOARD_ORIGIN_UTI,
        ]
    }

    pub fn record_own_change_count(&self, change_count: i64) {
        self.own_change_count.store(change_count, Ordering::Release);
        if change_count > 0 {
            record_virtual_clipboard_sequence(change_count as u64);
        }
    }

    pub fn own_change_count(&self) -> i64 {
        self.own_change_count.load(Ordering::Acquire)
    }

    pub fn should_suppress_change_count(&self, observed_change_count: i64) -> bool {
        let own = self.own_change_count.load(Ordering::Acquire);
        own >= 0 && own == observed_change_count
    }

    /// Installs a new virtual file/directory tree offer, replacing and cleaning up any prior offer.
    pub fn install_offer(
        &self,
        offer_id: u64,
        top_names: Vec<String>,
        entries: Vec<PasteboardPromiseTreeEntry>,
        reader: Arc<dyn RangeReader>,
    ) -> Result<usize, VirtualFileError> {
        if entries.len() > MAX_PROMISE_ENTRIES || top_names.len() > MAX_PROMISE_ENTRIES {
            return Err(VirtualFileError::InvalidFileName {
                raw: format!("{} entries", entries.len()),
                reason: "pasteboard promise exceeds maximum entry count".to_string(),
            });
        }
        let mut clean_tops = Vec::with_capacity(top_names.len());
        let mut seen_tops = HashSet::with_capacity(top_names.len());
        for name in top_names {
            let safe = sanitize_virtual_relative_path(&name, '/')?;
            if safe.contains('/') {
                return Err(VirtualFileError::InvalidFileName {
                    raw: name,
                    reason: "top-level promise item name must not contain path separators"
                        .to_string(),
                });
            }
            if !seen_tops.insert(safe.to_uppercase()) {
                return Err(VirtualFileError::InvalidFileName {
                    raw: name,
                    reason: "duplicate or case-colliding top-level promise item".to_string(),
                });
            }
            clean_tops.push(safe);
        }

        let mut clean_entries = Vec::with_capacity(entries.len());
        let mut seen_paths = HashSet::with_capacity(entries.len());
        let mut total_bytes = 0u64;
        for mut item in entries {
            item.relative_path = sanitize_virtual_relative_path(&item.relative_path, '/')?;
            if item.relative_path.split('/').count() > MAX_PROMISE_DEPTH {
                return Err(VirtualFileError::InvalidFileName {
                    raw: item.relative_path,
                    reason: "pasteboard promise path exceeds maximum nesting depth".to_string(),
                });
            }
            if !seen_paths.insert(item.relative_path.to_uppercase()) {
                return Err(VirtualFileError::InvalidFileName {
                    raw: item.relative_path,
                    reason: "duplicate or case-colliding promise entry path".to_string(),
                });
            }
            if !item.is_dir {
                if item.size_bytes > MAX_PROMISE_FILE_BYTES {
                    return Err(VirtualFileError::InvalidFileName {
                        raw: item.relative_path,
                        reason: "pasteboard promise file exceeds maximum size".to_string(),
                    });
                }
                total_bytes = total_bytes.checked_add(item.size_bytes).ok_or_else(|| {
                    VirtualFileError::InvalidFileName {
                        raw: item.relative_path.clone(),
                        reason: "pasteboard promise total byte size overflow".to_string(),
                    }
                })?;
                if total_bytes > MAX_PROMISE_TOTAL_BYTES {
                    return Err(VirtualFileError::InvalidFileName {
                        raw: item.relative_path,
                        reason: "pasteboard promise exceeds total byte quota".to_string(),
                    });
                }
            }
            clean_entries.push(item);
        }

        self.cancelled.store(false, Ordering::Release);
        let mut guard = self.active.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(prev) = guard.take() {
            if prev.offer_id != offer_id {
                let _ = fs::remove_dir_all(&prev.offer_dir);
            }
        }
        let offer_dir = self
            .stage_root
            .join(format!("offer-{offer_id}-{}", Uuid::new_v4().simple()));
        let count = clean_tops.len();
        *guard = Some(CachedOfferState {
            offer_id,
            top_names: clean_tops,
            entries: clean_entries,
            reader,
            staged_top_paths: None,
            offer_dir,
        });
        Ok(count)
    }

    /// Materializes the offer on first paste and returns cached top-level paths on subsequent pastes.
    pub fn fulfill_offer(&self, offer_id: u64) -> Result<Vec<PathBuf>, VirtualFileError> {
        let _fulfill_guard = self.fulfill_lock.lock().unwrap_or_else(|p| p.into_inner());
        if self.cancelled.load(Ordering::Acquire) {
            return Err(VirtualFileError::Cancelled { file_index: 0 });
        }

        let (offer_dir, entries, top_names, reader) = {
            let guard = self.active.lock().unwrap_or_else(|p| p.into_inner());
            let state = guard
                .as_ref()
                .ok_or_else(|| VirtualFileError::Disconnected {
                    file_index: 0,
                    reason: "no active pasteboard promise offer".to_string(),
                })?;
            if state.offer_id != offer_id {
                return Err(VirtualFileError::Disconnected {
                    file_index: 0,
                    reason: format!(
                        "pasteboard offer superseded (requested {offer_id}, active {})",
                        state.offer_id
                    ),
                });
            }

            if let Some(ref cached) = state.staged_top_paths {
                if !cached.is_empty() && cached.iter().all(|p| fs::symlink_metadata(p).is_ok()) {
                    return Ok(cached.clone());
                }
            }

            (
                state.offer_dir.clone(),
                state.entries.clone(),
                state.top_names.clone(),
                Arc::clone(&state.reader),
            )
        };

        if let Ok(meta) = fs::symlink_metadata(&self.stage_root) {
            if !meta.is_dir() {
                return Err(VirtualFileError::LocalIo {
                    context: "verify_mac_promise_stage_root",
                    reason: "staging root must be a non-symlink directory".to_string(),
                });
            }
        }
        create_private_dir_all(&self.stage_root, "create_mac_promise_stage_root")?;
        if !fs::symlink_metadata(&self.stage_root)
            .map(|m| m.is_dir())
            .unwrap_or(false)
        {
            return Err(VirtualFileError::LocalIo {
                context: "verify_mac_promise_stage_root",
                reason: "staging root must be a non-symlink directory".to_string(),
            });
        }
        if offer_dir.exists() {
            let _ = fs::remove_dir_all(&offer_dir);
        }
        create_private_dir_all(&offer_dir, "create_mac_promise_stage_dir")?;

        for entry in &entries {
            if self.cancelled.load(Ordering::Acquire) {
                let _ = fs::remove_dir_all(&offer_dir);
                return Err(VirtualFileError::Cancelled {
                    file_index: entry.source_file_index.unwrap_or(0),
                });
            }
            let target_path = join_relative_under(&offer_dir, &entry.relative_path)?;
            if entry.is_dir {
                create_private_dir_all(&target_path, "create_mac_promise_subdir")?;
                continue;
            }
            let file_index = entry
                .source_file_index
                .ok_or(VirtualFileError::InvalidFileIndex {
                    file_index: 0,
                    total_files: entries.len(),
                })?;
            if let Some(parent) = target_path.parent() {
                create_private_dir_all(parent, "create_mac_promise_parent")?;
            }
            if let Err(err) = stream_entry_to_target(
                &target_path,
                file_index,
                entry.size_bytes,
                entry.modified_unix_secs,
                Arc::clone(&reader),
                &self.cancelled,
            ) {
                let _ = fs::remove_dir_all(&offer_dir);
                return Err(err);
            }
        }

        if self.cancelled.load(Ordering::Acquire) {
            let _ = fs::remove_dir_all(&offer_dir);
            return Err(VirtualFileError::Cancelled { file_index: 0 });
        }

        let top_paths: Vec<PathBuf> = top_names.iter().map(|name| offer_dir.join(name)).collect();
        let mut guard = self.active.lock().unwrap_or_else(|p| p.into_inner());
        let Some(state) = guard.as_mut() else {
            let _ = fs::remove_dir_all(&offer_dir);
            return Err(VirtualFileError::Cancelled { file_index: 0 });
        };
        if state.offer_id != offer_id {
            let _ = fs::remove_dir_all(&offer_dir);
            return Err(VirtualFileError::Disconnected {
                file_index: 0,
                reason: format!(
                    "pasteboard offer superseded (requested {offer_id}, active {})",
                    state.offer_id
                ),
            });
        }
        state.staged_top_paths = Some(top_paths.clone());
        Ok(top_paths)
    }

    pub fn withdraw_current(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.own_change_count.store(-1, Ordering::Release);
        let prev = self.active.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(st) = prev {
            for entry in &st.entries {
                if let Some(idx) = entry.source_file_index {
                    st.reader.cancel(idx);
                }
            }
            let _ = fs::remove_dir_all(&st.offer_dir);
        }
    }

    pub fn cleanup_session_all(&self) {
        self.withdraw_current();
        let _ = fs::remove_dir_all(&self.stage_root);
    }
}

impl Drop for PasteboardPromiseStageCache {
    fn drop(&mut self) {
        self.cleanup_session_all();
    }
}

fn join_relative_under(base: &Path, clean_rel: &str) -> Result<PathBuf, VirtualFileError> {
    let mut out = base.to_path_buf();
    for seg in clean_rel.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(VirtualFileError::InvalidFileName {
                raw: clean_rel.to_string(),
                reason: "staging path contains invalid relative segment".to_string(),
            });
        }
        out.push(seg);
    }
    if !out.starts_with(base) {
        return Err(VirtualFileError::InvalidFileName {
            raw: clean_rel.to_string(),
            reason: "staging path escapes root directory".to_string(),
        });
    }
    Ok(out)
}

fn create_private_dir_all(path: &Path, context: &'static str) -> Result<(), VirtualFileError> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(path).map_err(|err| VirtualFileError::LocalIo {
        context,
        reason: err.to_string(),
    })
}

#[cfg(target_os = "macos")]
fn rename_exclusive(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let c_from = CString::new(from.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid source path"))?;
    let c_to = CString::new(to.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid target path"))?;
    let rc = unsafe { libc::renamex_np(c_from.as_ptr(), c_to.as_ptr(), libc::RENAME_EXCL) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(target_os = "macos"))]
fn rename_exclusive(from: &Path, to: &Path) -> std::io::Result<()> {
    if fs::symlink_metadata(to).is_ok() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "target path already exists",
        ));
    }
    fs::rename(from, to)
}

fn stream_entry_to_target(
    final_path: &Path,
    file_index: usize,
    size_bytes: u64,
    modified_unix_secs: Option<u64>,
    reader: Arc<dyn RangeReader>,
    cancel_flag: &AtomicBool,
) -> Result<(), VirtualFileError> {
    let parent = final_path.parent().ok_or(VirtualFileError::LocalIo {
        context: "mac_promise_target_parent",
        reason: "missing parent directory".to_string(),
    })?;
    let leaf = final_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file.bin");
    let mut desc = VirtualFileDescriptor::new(leaf, size_bytes)?;
    if let Some(ts) = modified_unix_secs {
        desc = desc.with_modified_unix_secs(ts);
    }
    let stream = VirtualFileStream::new(file_index, desc, reader);
    let part_path = parent.join(format!(".piulink-pb-{}.part", Uuid::new_v4().simple()));
    let mut open = OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    open.mode(0o600);
    let mut part_file = open
        .open(&part_path)
        .map_err(|err| VirtualFileError::LocalIo {
            context: "open_mac_promise_part",
            reason: err.to_string(),
        })?;

    let mut buf = vec![0u8; DEFAULT_CHUNK_BYTES];
    let write_res = (|| -> Result<(), VirtualFileError> {
        loop {
            if cancel_flag.load(Ordering::Acquire) {
                stream.cancel();
                return Err(VirtualFileError::Cancelled { file_index });
            }
            let n = stream.read_into(&mut buf)?;
            if n == 0 {
                break;
            }
            part_file
                .write_all(&buf[..n])
                .map_err(|err| VirtualFileError::LocalIo {
                    context: "write_mac_promise_part",
                    reason: err.to_string(),
                })?;
        }
        part_file.flush().map_err(|err| VirtualFileError::LocalIo {
            context: "flush_mac_promise_part",
            reason: err.to_string(),
        })?;
        Ok(())
    })();

    drop(part_file);
    if let Err(err) = write_res {
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }
    if let Err(err) = rename_exclusive(&part_path, final_path) {
        let _ = fs::remove_file(&part_path);
        return Err(VirtualFileError::LocalIo {
            context: "rename_mac_promise_part",
            reason: err.to_string(),
        });
    }
    Ok(())
}

/// Thread-safe macOS `NSPasteboardItemDataProvider` lazy virtual file promise session manager.
pub struct MacPasteboardPromiseManager {
    cache: Arc<PasteboardPromiseStageCache>,
    provider_raw: Mutex<usize>,
}

impl MacPasteboardPromiseManager {
    pub fn new(stage_root: PathBuf) -> Self {
        Self {
            cache: Arc::new(PasteboardPromiseStageCache::new(stage_root)),
            provider_raw: Mutex::new(0),
        }
    }

    pub fn stage_cache(&self) -> &Arc<PasteboardPromiseStageCache> {
        &self.cache
    }

    pub fn should_suppress_change_count(&self, change_count: i64) -> bool {
        self.cache.should_suppress_change_count(change_count)
    }

    /// Mounts a lazy virtual file/directory tree promise onto `NSPasteboard.generalPasteboard`.
    pub fn offer_virtual_tree(
        &self,
        offer_id: u64,
        top_names: Vec<String>,
        entries: Vec<PasteboardPromiseTreeEntry>,
        reader: Arc<dyn RangeReader>,
    ) -> Result<Option<u64>, VirtualFileError> {
        self.withdraw();
        let top_count = self
            .cache
            .install_offer(offer_id, top_names, entries, reader)?;
        if top_count == 0 {
            return Ok(None);
        }

        #[cfg(target_os = "macos")]
        {
            let (handle, new_cc) =
                objc_bridge::mount_pasteboard_promise(offer_id, top_count, Arc::clone(&self.cache))?;
            self.cache.record_own_change_count(new_cc);
            *self.provider_raw.lock().unwrap_or_else(|p| p.into_inner()) = handle as usize;
            Ok((new_cc > 0).then_some(new_cc as u64))
        }

        #[cfg(not(target_os = "macos"))]
        {
            Err(VirtualFileError::Unsupported {
                feature: "mac_pasteboard_promise",
            })
        }
    }

    pub fn withdraw(&self) {
        let prev_handle = {
            let mut guard = self.provider_raw.lock().unwrap_or_else(|p| p.into_inner());
            let raw = *guard;
            *guard = 0;
            raw
        };
        let expected_cc = self.cache.own_change_count();
        self.cache.withdraw_current();

        #[cfg(target_os = "macos")]
        if prev_handle != 0 {
            let cleared_cc = objc_bridge::withdraw_pasteboard_promise(
                prev_handle as *mut std::ffi::c_void,
                expected_cc,
            );
            if cleared_cc > 0 {
                record_virtual_clipboard_sequence(cleared_cc as u64);
            }
        }

        #[cfg(not(target_os = "macos"))]
        {
            let _ = (prev_handle, expected_cc);
        }
    }

    pub fn shutdown_and_cleanup(&self) {
        self.withdraw();
        self.cache.cleanup_session_all();
    }
}

impl Drop for MacPasteboardPromiseManager {
    fn drop(&mut self) {
        self.shutdown_and_cleanup();
    }
}

/// Reads local real file paths from macOS `NSPasteboard.generalPasteboard`,
/// skipping our own `changeCount`, `PiuLinkVirtualClipboardOrigin`, and `org.nspasteboard.TransientType`.
pub fn read_mac_pasteboard_local_files(skip_own_change_count: i64) -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        objc_bridge::read_local_file_paths(skip_own_change_count)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = skip_own_change_count;
        Vec::new()
    }
}

#[cfg(target_os = "macos")]
mod objc_bridge {
    use std::{
        ffi::{c_char, c_void, CStr, CString},
        path::PathBuf,
        ptr,
        sync::{Arc, Mutex, Once},
    };

    use super::{
        PasteboardPromiseStageCache, VirtualFileError, MAC_PASTEBOARD_FILE_URL_UTI,
        MAC_PASTEBOARD_ORIGIN_UTI, MAC_PASTEBOARD_TRANSIENT_UTI,
    };

    type ObjcId = *mut c_void;
    type ObjcClass = *mut c_void;
    type ObjcSel = *const c_void;
    type ObjcProtocol = *mut c_void;

    #[link(name = "objc")]
    extern "C" {
        fn objc_getClass(name: *const c_char) -> ObjcClass;
        fn objc_getProtocol(name: *const c_char) -> ObjcProtocol;
        fn objc_allocateClassPair(
            superclass: ObjcClass,
            name: *const c_char,
            extra_bytes: usize,
        ) -> ObjcClass;
        fn objc_registerClassPair(cls: ObjcClass);
        fn class_addMethod(
            cls: ObjcClass,
            sel: ObjcSel,
            imp: *const c_void,
            types: *const c_char,
        ) -> bool;
        fn class_addProtocol(cls: ObjcClass, protocol: ObjcProtocol) -> bool;
        fn sel_registerName(name: *const c_char) -> ObjcSel;
        fn object_getIndexedIvars(obj: ObjcId) -> *mut c_void;
        fn objc_msgSend();
    }

    #[link(name = "AppKit", kind = "framework")]
    extern "C" {}
    #[link(name = "Foundation", kind = "framework")]
    extern "C" {}

    struct ProviderState {
        offer_id: u64,
        items: Vec<usize>,
        cache: Arc<PasteboardPromiseStageCache>,
        withdrawn: bool,
    }

    #[repr(C)]
    struct ProviderIvar {
        state: *mut Mutex<ProviderState>,
    }

    static REGISTER_ONCE: Once = Once::new();
    const PROVIDER_CLASS_NAME: &[u8] = b"PiuLinkPasteboardPromiseProvider\0";

    unsafe fn sel(name: &[u8]) -> ObjcSel {
        sel_registerName(name.as_ptr().cast::<c_char>())
    }

    unsafe fn cls(name: &[u8]) -> ObjcClass {
        objc_getClass(name.as_ptr().cast::<c_char>())
    }

    unsafe fn msg0(obj: ObjcId, selector: ObjcSel) -> ObjcId {
        let f: unsafe extern "C" fn(ObjcId, ObjcSel) -> ObjcId = std::mem::transmute(objc_msgSend as *const ());
        f(obj, selector)
    }

    unsafe fn msg1(obj: ObjcId, selector: ObjcSel, a1: ObjcId) -> ObjcId {
        let f: unsafe extern "C" fn(ObjcId, ObjcSel, ObjcId) -> ObjcId =
            std::mem::transmute(objc_msgSend as *const ());
        f(obj, selector, a1)
    }

    unsafe fn msg2(obj: ObjcId, selector: ObjcSel, a1: ObjcId, a2: ObjcId) -> ObjcId {
        let f: unsafe extern "C" fn(ObjcId, ObjcSel, ObjcId, ObjcId) -> ObjcId =
            std::mem::transmute(objc_msgSend as *const ());
        f(obj, selector, a1, a2)
    }

    unsafe fn msg0_i64(obj: ObjcId, selector: ObjcSel) -> i64 {
        let f: unsafe extern "C" fn(ObjcId, ObjcSel) -> i64 =
            std::mem::transmute(objc_msgSend as *const ());
        f(obj, selector)
    }

    unsafe fn msg1_bool(obj: ObjcId, selector: ObjcSel, a1: ObjcId) -> bool {
        let f: unsafe extern "C" fn(ObjcId, ObjcSel, ObjcId) -> i8 =
            std::mem::transmute(objc_msgSend as *const ());
        f(obj, selector, a1) != 0
    }

    unsafe fn nsstring(s: &str) -> ObjcId {
        let cstr = CString::new(s).unwrap_or_else(|_| CString::new("").unwrap());
        let f: unsafe extern "C" fn(ObjcClass, ObjcSel, *const c_char) -> ObjcId =
            std::mem::transmute(objc_msgSend as *const ());
        f(
            cls(b"NSString\0"),
            sel(b"stringWithUTF8String:\0"),
            cstr.as_ptr(),
        )
    }

    unsafe extern "C" fn provide_data_for_type(
        this: ObjcId,
        _cmd: ObjcSel,
        _pasteboard: ObjcId,
        item: ObjcId,
        data_type: ObjcId,
    ) {
        let ivar = &*(object_getIndexedIvars(this).cast::<ProviderIvar>());
        if ivar.state.is_null() || item.is_null() || data_type.is_null() {
            return;
        }
        let file_url_type = nsstring(MAC_PASTEBOARD_FILE_URL_UTI);
        if !msg1_bool(data_type, sel(b"isEqualToString:\0"), file_url_type) {
            return;
        }

        let (offer_id, item_idx, cache) = {
            let state_mutex = &*ivar.state;
            let guard = state_mutex.lock().unwrap_or_else(|p| p.into_inner());
            if guard.withdrawn {
                return;
            }
            let Some(pos) = guard.items.iter().position(|&ptr_val| ptr_val == item as usize) else {
                return;
            };
            (guard.offer_id, pos, Arc::clone(&guard.cache))
        };

        let Ok(paths) = cache.fulfill_offer(offer_id) else {
            return;
        };
        let Some(target_path) = paths.get(item_idx) else {
            return;
        };
        let Some(utf8) = target_path.to_str() else {
            return;
        };

        let ns_path = nsstring(utf8);
        let ns_url = msg1(cls(b"NSURL\0"), sel(b"fileURLWithPath:\0"), ns_path);
        if ns_url.is_null() {
            return;
        }
        let abs_str = msg0(ns_url, sel(b"absoluteString\0"));
        if abs_str.is_null() {
            return;
        }
        let _ = msg2(item, sel(b"setString:forType:\0"), abs_str, file_url_type);
    }

    unsafe extern "C" fn finished_with_provider(
        _this: ObjcId,
        _cmd: ObjcSel,
        _pasteboard: ObjcId,
    ) {
    }

    #[repr(C)]
    struct ObjcSuper {
        receiver: ObjcId,
        super_class: ObjcClass,
    }

    extern "C" {
        fn objc_msgSendSuper(sup: *mut ObjcSuper, op: ObjcSel);
    }

    unsafe extern "C" fn provider_dealloc(this: ObjcId, _cmd: ObjcSel) {
        let ivar = &mut *(object_getIndexedIvars(this).cast::<ProviderIvar>());
        if !ivar.state.is_null() {
            drop(Box::from_raw(ivar.state));
            ivar.state = ptr::null_mut();
        }
        let mut sup = ObjcSuper {
            receiver: this,
            super_class: cls(b"NSObject\0"),
        };
        objc_msgSendSuper(&mut sup, sel(b"dealloc\0"));
    }

    fn ensure_provider_class() -> ObjcClass {
        REGISTER_ONCE.call_once(|| unsafe {
            let super_cls = cls(b"NSObject\0");
            let new_cls = objc_allocateClassPair(
                super_cls,
                PROVIDER_CLASS_NAME.as_ptr().cast::<c_char>(),
                std::mem::size_of::<ProviderIvar>(),
            );
            if !new_cls.is_null() {
                let proto = objc_getProtocol(b"NSPasteboardItemDataProvider\0".as_ptr().cast());
                if !proto.is_null() {
                    class_addProtocol(new_cls, proto);
                }
                class_addMethod(
                    new_cls,
                    sel(b"pasteboard:item:provideDataForType:\0"),
                    provide_data_for_type as *const c_void,
                    b"v@:@@@\0".as_ptr().cast(),
                );
                class_addMethod(
                    new_cls,
                    sel(b"pasteboardFinishedWithDataProvider:\0"),
                    finished_with_provider as *const c_void,
                    b"v@:@\0".as_ptr().cast(),
                );
                class_addMethod(
                    new_cls,
                    sel(b"dealloc\0"),
                    provider_dealloc as *const c_void,
                    b"v@:\0".as_ptr().cast(),
                );
                objc_registerClassPair(new_cls);
            }
        });
        unsafe { cls(PROVIDER_CLASS_NAME) }
    }

    pub(super) fn mount_pasteboard_promise(
        offer_id: u64,
        top_item_count: usize,
        cache: Arc<PasteboardPromiseStageCache>,
    ) -> Result<(*mut c_void, i64), VirtualFileError> {
        unsafe {
            let provider_cls = ensure_provider_class();
            if provider_cls.is_null() {
                return Err(VirtualFileError::Platform {
                    reason: "failed to register PiuLinkPasteboardPromiseProvider class".to_string(),
                });
            }
            let provider = msg0(msg0(provider_cls, sel(b"alloc\0")), sel(b"init\0"));
            if provider.is_null() {
                return Err(VirtualFileError::Platform {
                    reason: "failed to instantiate PiuLinkPasteboardPromiseProvider".to_string(),
                });
            }

            let arr = msg0(cls(b"NSMutableArray\0"), sel(b"array\0"));
            let empty_data = msg0(cls(b"NSData\0"), sel(b"data\0"));
            let file_url_type = nsstring(MAC_PASTEBOARD_FILE_URL_UTI);
            let transient_type = nsstring(MAC_PASTEBOARD_TRANSIENT_UTI);
            let origin_type = nsstring(MAC_PASTEBOARD_ORIGIN_UTI);
            let types_arr = msg1(cls(b"NSArray\0"), sel(b"arrayWithObject:\0"), file_url_type);

            let mut item_ptrs = Vec::with_capacity(top_item_count);
            for _ in 0..top_item_count {
                let item = msg0(
                    msg0(cls(b"NSPasteboardItem\0"), sel(b"alloc\0")),
                    sel(b"init\0"),
                );
                let _ = msg2(
                    item,
                    sel(b"setDataProvider:forTypes:\0"),
                    provider,
                    types_arr,
                );
                let _ = msg2(item, sel(b"setData:forType:\0"), empty_data, transient_type);
                let _ = msg2(item, sel(b"setData:forType:\0"), empty_data, origin_type);
                let _ = msg1(arr, sel(b"addObject:\0"), item);
                let _ = msg0(item, sel(b"release\0"));
                item_ptrs.push(item as usize);
            }

            let state = Box::new(Mutex::new(ProviderState {
                offer_id,
                items: item_ptrs,
                cache,
                withdrawn: false,
            }));
            let ivar = &mut *(object_getIndexedIvars(provider).cast::<ProviderIvar>());
            ivar.state = Box::into_raw(state);

            let pb = msg0(cls(b"NSPasteboard\0"), sel(b"generalPasteboard\0"));
            let _ = msg0(pb, sel(b"clearContents\0"));
            let ok = msg1_bool(pb, sel(b"writeObjects:\0"), arr);
            if !ok {
                let _ = msg0(provider, sel(b"release\0"));
                return Err(VirtualFileError::Platform {
                    reason: "NSPasteboard writeObjects failed".to_string(),
                });
            }
            let cc = msg0_i64(pb, sel(b"changeCount\0"));
            Ok((provider, cc))
        }
    }

    pub(super) fn withdraw_pasteboard_promise(
        provider_handle: *mut c_void,
        expected_change_count: i64,
    ) -> i64 {
        if provider_handle.is_null() {
            return -1;
        }
        unsafe {
            let ivar = &*(object_getIndexedIvars(provider_handle).cast::<ProviderIvar>());
            if !ivar.state.is_null() {
                let state_mutex = &*ivar.state;
                let mut guard = state_mutex.lock().unwrap_or_else(|p| p.into_inner());
                guard.withdrawn = true;
                guard.items.clear();
            }
            let mut after_clear = -1i64;
            if expected_change_count >= 0 {
                let pb = msg0(cls(b"NSPasteboard\0"), sel(b"generalPasteboard\0"));
                if msg0_i64(pb, sel(b"changeCount\0")) == expected_change_count {
                    let _ = msg0(pb, sel(b"clearContents\0"));
                    after_clear = msg0_i64(pb, sel(b"changeCount\0"));
                }
            }
            let _ = msg0(provider_handle, sel(b"release\0"));
            after_clear
        }
    }

    pub(super) fn read_local_file_paths(skip_own_change_count: i64) -> Vec<PathBuf> {
        unsafe {
            let pb = msg0(cls(b"NSPasteboard\0"), sel(b"generalPasteboard\0"));
            if pb.is_null() {
                return Vec::new();
            }
            let cc = msg0_i64(pb, sel(b"changeCount\0"));
            if skip_own_change_count >= 0 && cc == skip_own_change_count {
                return Vec::new();
            }

            let skip_types = msg0(cls(b"NSMutableArray\0"), sel(b"array\0"));
            for marker in [
                MAC_PASTEBOARD_ORIGIN_UTI,
                MAC_PASTEBOARD_TRANSIENT_UTI,
                "org.nspasteboard.ConcealedType",
                "org.nspasteboard.AutoGeneratedType",
            ] {
                let _ = msg1(skip_types, sel(b"addObject:\0"), nsstring(marker));
            }
            let found = msg1(pb, sel(b"availableTypeFromArray:\0"), skip_types);
            if !found.is_null() {
                return Vec::new();
            }

            let url_classes = msg1(cls(b"NSArray\0"), sel(b"arrayWithObject:\0"), cls(b"NSURL\0"));
            let urls = msg2(
                pb,
                sel(b"readObjectsForClasses:options:\0"),
                url_classes,
                ptr::null_mut(),
            );
            if urls.is_null() {
                return Vec::new();
            }
            let count = msg0_i64(urls, sel(b"count\0"));
            let mut out = Vec::new();
            let obj_at: unsafe extern "C" fn(ObjcId, ObjcSel, usize) -> ObjcId =
                std::mem::transmute(objc_msgSend as *const ());
            let utf8_fn: unsafe extern "C" fn(ObjcId, ObjcSel) -> *const c_char =
                std::mem::transmute(objc_msgSend as *const ());
            for i in 0..(count.max(0) as usize) {
                let url = obj_at(urls, sel(b"objectAtIndex:\0"), i);
                if url.is_null() {
                    continue;
                }
                if !msg1_bool(url, sel(b"isFileURL\0"), ptr::null_mut()) {
                    continue;
                }
                let path_obj = msg0(url, sel(b"path\0"));
                if path_obj.is_null() {
                    continue;
                }
                let cptr = utf8_fn(path_obj, sel(b"UTF8String\0"));
                if cptr.is_null() {
                    continue;
                }
                if let Ok(s) = CStr::from_ptr(cptr).to_str() {
                    if !s.is_empty() {
                        out.push(PathBuf::from(s));
                    }
                }
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{mpsc, Condvar};
    use std::time::Duration;

    struct BlockingReader {
        entered: mpsc::SyncSender<()>,
        state: Mutex<bool>,
        cv: Condvar,
    }

    impl RangeReader for BlockingReader {
        fn read_range(
            &self,
            file_index: usize,
            _offset: u64,
            _len: usize,
        ) -> Result<Vec<u8>, VirtualFileError> {
            let _ = self.entered.try_send(());
            let mut cancelled = self.state.lock().unwrap();
            while !*cancelled {
                cancelled = self.cv.wait(cancelled).unwrap();
            }
            Err(VirtualFileError::Cancelled { file_index })
        }

        fn cancel(&self, _file_index: usize) {
            let mut cancelled = self.state.lock().unwrap();
            *cancelled = true;
            self.cv.notify_all();
        }
    }

    #[test]
    fn withdraw_current_cancels_in_flight_fulfill_offer_without_deadlocking() {
        let root = std::env::temp_dir().join(format!("piulink-pb-test-{}", Uuid::new_v4().simple()));
        let cache = Arc::new(PasteboardPromiseStageCache::new(root.clone()));
        let (tx, rx) = mpsc::sync_channel(1);
        let reader = Arc::new(BlockingReader {
            entered: tx,
            state: Mutex::new(false),
            cv: Condvar::new(),
        });
        let entries = vec![PasteboardPromiseTreeEntry {
            relative_path: "big.bin".to_string(),
            is_dir: false,
            size_bytes: 1024,
            modified_unix_secs: None,
            source_file_index: Some(0),
        }];
        cache
            .install_offer(42, vec!["big.bin".to_string()], entries, reader)
            .unwrap();

        let cache_bg = Arc::clone(&cache);
        let handle = std::thread::spawn(move || cache_bg.fulfill_offer(42));
        rx.recv_timeout(Duration::from_secs(3))
            .expect("fulfill_offer entered read_range");

        cache.withdraw_current();

        let res = handle.join().expect("fulfill_offer thread joined");
        assert!(matches!(res, Err(VirtualFileError::Cancelled { .. })), "{res:?}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn concurrent_fulfill_offer_serializes_and_fetches_once() {
        use std::sync::{atomic::AtomicUsize, Barrier};

        struct CountingDelayedReader {
            calls: AtomicUsize,
            payload: Vec<u8>,
        }

        impl RangeReader for CountingDelayedReader {
            fn read_range(
                &self,
                _file_index: usize,
                offset: u64,
                length: usize,
            ) -> Result<Vec<u8>, VirtualFileError> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(40));
                let start = (offset as usize).min(self.payload.len());
                let end = start.saturating_add(length).min(self.payload.len());
                Ok(self.payload[start..end].to_vec())
            }

            fn cancel(&self, _file_index: usize) {}
        }

        let root = std::env::temp_dir().join(format!("piulink-pb-conc-{}", Uuid::new_v4().simple()));
        let cache = Arc::new(PasteboardPromiseStageCache::new(root.clone()));
        let payload = b"hello-pasteboard-concurrent-payload".to_vec();
        let reader = Arc::new(CountingDelayedReader {
            calls: AtomicUsize::new(0),
            payload: payload.clone(),
        });
        let entries = vec![PasteboardPromiseTreeEntry {
            relative_path: "doc.txt".to_string(),
            is_dir: false,
            size_bytes: payload.len() as u64,
            modified_unix_secs: None,
            source_file_index: Some(0),
        }];
        cache
            .install_offer(99, vec!["doc.txt".to_string()], entries, Arc::clone(&reader) as Arc<dyn RangeReader>)
            .unwrap();

        let barrier = Arc::new(Barrier::new(3));
        let mut handles = Vec::new();
        for _ in 0..3 {
            let cache_c = Arc::clone(&cache);
            let barrier_c = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier_c.wait();
                cache_c.fulfill_offer(99)
            }));
        }

        let mut results = Vec::new();
        for h in handles {
            results.push(h.join().unwrap().expect("concurrent fulfill_offer must succeed"));
        }
        assert_eq!(results[0], results[1]);
        assert_eq!(results[1], results[2]);
        assert_eq!(fs::read(&results[0][0]).unwrap(), payload);
        assert_eq!(
            reader.calls.load(Ordering::SeqCst),
            1,
            "file must be fetched only once across concurrent callers"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
