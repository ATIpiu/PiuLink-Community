//! Same-adapter desktop snapshots shared by independent D3D11 devices.

use anyhow::{bail, ensure, Context, Result};
use std::cell::Cell;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicU64, Ordering};
use windows::{
    core::{Error, Interface, HRESULT, PCWSTR},
    Win32::{
        Foundation::{
            DuplicateHandle, DUPLICATE_SAME_ACCESS, ERROR_INVALID_PARAMETER, HANDLE, S_OK,
            WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::{
                D3D11CreateDevice, ID3D11Device, ID3D11Device1, ID3D11DeviceContext, ID3D11Texture2D,
                D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX, D3D11_RESOURCE_MISC_SHARED_NTHANDLE,
                D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
                D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION,
            },
            Dxgi::{
                Common::{
                    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8X8_UNORM,
                    DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
                },
                IDXGIAdapter1, IDXGIKeyedMutex, IDXGIResource1, DXGI_SHARED_RESOURCE_READ,
            },
        },
        System::Threading::{
            GetCurrentProcess, OpenProcess, WaitForSingleObject, PROCESS_DUP_HANDLE,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        },
    },
};
use windows_sys::Win32::{
    Foundation::INVALID_HANDLE_VALUE,
    Security::{
        EqualSid, GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel,
        TokenUser, TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TOKEN_USER,
    },
    System::{
        Memory::{
            CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP,
            FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
        },
        Threading::{
            CreateEventW, OpenProcessToken, QueryFullProcessImageNameW, ResetEvent, SetEvent,
            PROCESS_NAME_WIN32,
        },
    },
};

const SHARED_FLAGS: u32 =
    (D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0 | D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0) as u32;
const SHARED_BINDINGS: u32 = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;

fn description(texture: &ID3D11Texture2D) -> Result<D3D11_TEXTURE2D_DESC> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { texture.GetDesc(&mut desc) };
    ensure!(
        (1..=D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION).contains(&desc.Width)
            && (1..=D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION).contains(&desc.Height)
            && desc.ArraySize > 0
            && desc.MipLevels > 0
            && desc.SampleDesc.Count == 1
            && desc.SampleDesc.Quality == 0
            && matches!(
                desc.Format,
                DXGI_FORMAT_B8G8R8A8_UNORM
                    | DXGI_FORMAT_B8G8R8X8_UNORM
                    | DXGI_FORMAT_R8G8B8A8_UNORM
                    | DXGI_FORMAT_R16G16B16A16_FLOAT
            ),
        "unsupported shared capture texture"
    );
    Ok(desc)
}

struct Release<'a>(Option<&'a IDXGIKeyedMutex>);

impl Release<'_> {
    fn finish(mut self) -> windows::core::Result<()> {
        unsafe { self.0.take().unwrap().ReleaseSync(0) }
    }
}

impl Drop for Release<'_> {
    fn drop(&mut self) {
        if let Some(mutex) = self.0.take() {
            let _ = unsafe { mutex.ReleaseSync(0) };
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum SlotAccess<T> {
    Acquired(T),
    Busy,
    Abandoned,
}

impl<T> SlotAccess<T> {
    #[cfg(test)]
    fn into_option(self) -> Option<T> {
        match self {
            Self::Acquired(value) => Some(value),
            Self::Busy | Self::Abandoned => None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum AcquireOutcome {
    Acquired,
    Busy,
    Abandoned,
    Error,
}

fn classify_acquire_status(status: HRESULT) -> AcquireOutcome {
    if status == S_OK {
        AcquireOutcome::Acquired
    } else if status.0 == WAIT_TIMEOUT.0 as i32 {
        AcquireOutcome::Busy
    } else if status.0 == WAIT_ABANDONED.0 as i32 {
        AcquireOutcome::Abandoned
    } else {
        AcquireOutcome::Error
    }
}

fn access<T>(
    mutex: &IDXGIKeyedMutex,
    wait_ms: u32,
    operation: impl FnOnce() -> Result<T>,
) -> Result<SlotAccess<T>> {
    // The generated Result<()> erases WAIT_TIMEOUT and WAIT_ABANDONED.
    let status = unsafe { (mutex.vtable().AcquireSync)(mutex.as_raw(), 0, wait_ms) };
    match classify_acquire_status(status) {
        AcquireOutcome::Busy => return Ok(SlotAccess::Busy),
        AcquireOutcome::Abandoned => {
            // WAIT_ABANDONED still grants ownership of the keyed mutex. Release it
            // immediately so the slot recovers without tearing down the publisher
            // or sibling readers.
            let _ = Release(Some(mutex)).finish();
            return Ok(SlotAccess::Abandoned);
        }
        AcquireOutcome::Error => {
            return Err(Error::from_hresult(status)).context("acquiring shared capture texture");
        }
        AcquireOutcome::Acquired => {}
    }
    let guard = Release(Some(mutex));
    let result = operation();
    let released = guard.finish().context("releasing shared capture texture");
    let value = result?;
    released?;
    Ok(SlotAccess::Acquired(value))
}

pub(crate) struct Published {
    metadata: OwnedHandle,
    latest: Latest,
    ready: OwnedHandle,
    slot_events: [OwnedHandle; MAX_READERS],
    notifier: ReaderNotifier,
    slots: [Slot; SLOT_COUNT],
    next: usize,
    generation: u64,
    context: ID3D11DeviceContext,
    desc: D3D11_TEXTURE2D_DESC,
}

impl Drop for Published {
    fn drop(&mut self) {
        self.notifier.close_all(&self.latest);
    }
}

const SLOT_COUNT: usize = 3;
const MAX_READERS: usize = 16;
pub(crate) const HANDLE_COUNT: usize = SLOT_COUNT + 2 + MAX_READERS;

const STATE_FREE: u64 = 0;
const STATE_ACTIVE: u64 = 2;
const STATE_CLOSING: u64 = 3;

fn pack_reader_meta(state: u64, pid: u32) -> u64 {
    (state << 32) | u64::from(pid)
}

fn unpack_reader_meta(meta: u64) -> (u64, u32) {
    (meta >> 32, meta as u32)
}

#[repr(C)]
struct ReaderSlot {
    meta: AtomicU64,
}

#[repr(C)]
struct SharedMetadata {
    token: AtomicU64,
    reader_slots: [ReaderSlot; MAX_READERS],
}

struct Latest(MEMORY_MAPPED_VIEW_ADDRESS);

impl Latest {
    fn map(handle: &OwnedHandle, access: FILE_MAP) -> Result<Self> {
        let view = unsafe {
            MapViewOfFile(handle.as_raw_handle(), access, 0, 0, size_of::<SharedMetadata>())
        };
        if view.Value.is_null() {
            return Err(Error::from_thread()).context("mapping shared capture metadata");
        }
        Ok(Self(view))
    }

    fn metadata(&self) -> &SharedMetadata {
        // The page-file mapping starts zeroed and page aligned. Both processes
        // access these fields only with native atomic operations.
        unsafe { &*self.0.Value.cast::<SharedMetadata>() }
    }

    fn token(&self) -> &AtomicU64 {
        &self.metadata().token
    }

    fn reader_slots(&self) -> &[ReaderSlot; MAX_READERS] {
        &self.metadata().reader_slots
    }
}

impl Drop for Latest {
    fn drop(&mut self) {
        unsafe { UnmapViewOfFile(self.0) };
    }
}

struct Slot {
    handle: OwnedHandle,
    texture: ID3D11Texture2D,
    mutex: IDXGIKeyedMutex,
}

impl Slot {
    fn new(device: &ID3D11Device, desc: &D3D11_TEXTURE2D_DESC) -> Result<Self> {
        let texture = super::gpu::texture(
            device,
            &D3D11_TEXTURE2D_DESC {
                Width: desc.Width,
                Height: desc.Height,
                MipLevels: 1,
                ArraySize: 1,
                Format: desc.Format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: SHARED_BINDINGS,
                MiscFlags: SHARED_FLAGS,
                ..Default::default()
            },
        )
        .context("allocating shared capture texture")?;
        let resource: IDXGIResource1 = texture.cast()?;
        let handle = unsafe {
            resource.CreateSharedHandle(None, DXGI_SHARED_RESOURCE_READ.0, PCWSTR::null())
        }
        .context("creating unnamed capture texture handle")?;
        let handle = unsafe { OwnedHandle::from_raw_handle(handle.0) };
        Ok(Self {
            handle,
            mutex: texture.cast()?,
            texture,
        })
    }
}

impl Published {
    pub(crate) fn new(source: &ID3D11Texture2D) -> Result<Self> {
        let desc = description(source)?;
        let device = unsafe { source.GetDevice() }?;
        let metadata = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE, 0,
                size_of::<SharedMetadata>() as u32, std::ptr::null(),
            )
        };
        if metadata.is_null() {
            return Err(Error::from_thread()).context("creating shared capture metadata");
        }
        let metadata = unsafe { OwnedHandle::from_raw_handle(metadata) };
        let latest = Latest::map(&metadata, FILE_MAP_WRITE)?;
        let ready = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        if ready.is_null() {
            return Err(Error::from_thread()).context("creating shared capture event");
        }
        let ready = unsafe { OwnedHandle::from_raw_handle(ready) };
        let slot_events = create_reader_slot_events()?;
        Ok(Self {
            metadata,
            latest,
            ready,
            slot_events,
            notifier: ReaderNotifier::new(),
            slots: [
                Slot::new(&device, &desc)?,
                Slot::new(&device, &desc)?,
                Slot::new(&device, &desc)?,
            ],
            next: 0,
            generation: 0,
            context: unsafe { device.GetImmediateContext() }?,
            desc,
        })
    }

    pub(crate) fn handles(&self) -> [usize; HANDLE_COUNT] {
        let mut out = [0usize; HANDLE_COUNT];
        out[0] = self.metadata.as_raw_handle() as usize;
        out[1] = self.ready.as_raw_handle() as usize;
        out[2] = self.slots[0].handle.as_raw_handle() as usize;
        out[3] = self.slots[1].handle.as_raw_handle() as usize;
        out[4] = self.slots[2].handle.as_raw_handle() as usize;
        for (i, ev) in self.slot_events.iter().enumerate() {
            out[SLOT_COUNT + 2 + i] = ev.as_raw_handle() as usize;
        }
        out
    }

    pub(crate) fn publish(
        &mut self,
        source: &ID3D11Texture2D,
        slice: u32,
    ) -> Result<bool> {
        let desc = description(source)?;
        ensure!(
            (desc.Width, desc.Height, desc.Format) == (self.desc.Width, self.desc.Height, self.desc.Format)
                && slice < desc.ArraySize,
            "shared capture source changed"
        );
        let subresource = slice.checked_mul(desc.MipLevels).context("invalid capture subresource")?;
        let generation = self.generation + 1;
        for offset in 0..SLOT_COUNT {
            let index = (self.next + offset) % SLOT_COUNT;
            let slot = &self.slots[index];
            let outcome = access(&slot.mutex, 0, || {
                unsafe {
                    self.context.CopySubresourceRegion(
                        &slot.texture, 0, 0, 0, 0, source, subresource, None,
                    );
                }
                // Publish before unlock so even when rewriting the current slot,
                // the reader can detect a frame change after acquiring its lock.
                self.latest.token().store((generation << 2) | index as u64, Ordering::Release);
                Ok(())
            })?;
            match outcome {
                SlotAccess::Acquired(()) => {
                    self.generation = generation;
                    self.next = (index + 1) % SLOT_COUNT;
                    self.notifier
                        .notify(&self.ready, &self.slot_events, &self.latest);
                    return Ok(true);
                }
                SlotAccess::Busy => {}
                SlotAccess::Abandoned => {
                    eprintln!("Shared capture slot {index} was abandoned by a reader; skipping");
                }
            }
        }
        Ok(false)
    }
}

pub(crate) struct Reader {
    publisher: OwnedHandle,
    latest: Latest,
    event: OwnedHandle,
    reader_slot: Option<usize>,
    last_read: Cell<u64>,
    textures: Vec<ID3D11Texture2D>,
    mutexes: Vec<IDXGIKeyedMutex>,
}

fn is_reader_alive(cached: &mut Option<(u32, OwnedHandle)>, pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    if cached
        .as_ref()
        .is_none_or(|(cached_pid, _)| *cached_pid != pid)
    {
        *cached = None;
        match unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
            Ok(handle) => {
                *cached = Some((pid, unsafe { OwnedHandle::from_raw_handle(handle.0) }));
            }
            Err(err) => {
                // ERROR_INVALID_PARAMETER means the PID does not exist anymore.
                // On any other error (e.g. access denied), avoid falsely reaping a live reader.
                return err.code() != HRESULT::from_win32(ERROR_INVALID_PARAMETER.0);
            }
        }
    }
    if let Some((_, handle)) = cached.as_ref() {
        matches!(
            unsafe { WaitForSingleObject(HANDLE(handle.as_raw_handle()), 0) },
            WAIT_TIMEOUT
        )
    } else {
        true
    }
}

fn create_reader_slot_events() -> Result<[OwnedHandle; MAX_READERS]> {
    let mut events = Vec::with_capacity(MAX_READERS);
    for _ in 0..MAX_READERS {
        let h = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        if h.is_null() {
            return Err(Error::from_thread()).context("creating shared capture reader event");
        }
        events.push(unsafe { OwnedHandle::from_raw_handle(h) });
    }
    events
        .try_into()
        .map_err(|_| anyhow::anyhow!("unexpected reader slot event count"))
}

struct ReaderNotifier {
    procs: [Option<(u32, OwnedHandle)>; MAX_READERS],
}

impl ReaderNotifier {
    fn new() -> Self {
        Self {
            procs: std::array::from_fn(|_| None),
        }
    }

    fn reap_slot(&mut self, idx: usize, slot: &ReaderSlot) {
        self.procs[idx] = None;
        slot.meta.store(STATE_FREE, Ordering::Release);
    }

    fn notify(
        &mut self,
        ready: &OwnedHandle,
        slot_events: &[OwnedHandle; MAX_READERS],
        latest: &Latest,
    ) {
        unsafe { SetEvent(ready.as_raw_handle()) };
        for (idx, slot) in latest.reader_slots().iter().enumerate() {
            let meta = slot.meta.load(Ordering::Acquire);
            let (state, pid) = unpack_reader_meta(meta);
            match state {
                STATE_FREE => {
                    self.procs[idx] = None;
                }
                STATE_CLOSING => {
                    self.reap_slot(idx, slot);
                }
                STATE_ACTIVE => {
                    if !is_reader_alive(&mut self.procs[idx], pid) {
                        self.reap_slot(idx, slot);
                        continue;
                    }
                    unsafe { SetEvent(slot_events[idx].as_raw_handle()) };
                }
                _ => {
                    self.reap_slot(idx, slot);
                }
            }
        }
    }

    fn close_all(&mut self, latest: &Latest) {
        for (idx, slot) in latest.reader_slots().iter().enumerate() {
            let meta = slot.meta.load(Ordering::Acquire);
            let (state, _) = unpack_reader_meta(meta);
            if state != STATE_FREE {
                self.reap_slot(idx, slot);
            } else {
                self.procs[idx] = None;
            }
        }
    }
}

fn register_reader_event(
    publisher: &OwnedHandle,
    latest: &Latest,
    slot_handles: &[usize; MAX_READERS],
    fallback_event: usize,
) -> Result<(OwnedHandle, Option<usize>)> {
    let pid = std::process::id();
    for (idx, slot) in latest.reader_slots().iter().enumerate() {
        if slot
            .meta
            .compare_exchange(
                STATE_FREE,
                pack_reader_meta(STATE_ACTIVE, pid),
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            match duplicate_handle(publisher, slot_handles[idx]) {
                Ok(event) => {
                    unsafe { ResetEvent(event.as_raw_handle()) };
                    return Ok((event, Some(idx)));
                }
                Err(err) => {
                    let _ = slot.meta.compare_exchange(
                        pack_reader_meta(STATE_ACTIVE, pid),
                        STATE_FREE,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    );
                    return Err(err);
                }
            }
        }
    }
    Ok((duplicate_handle(publisher, fallback_event)?, None))
}

fn unregister_reader_event(latest: &Latest, slot: Option<usize>) {
    if let Some(idx) = slot {
        let pid = std::process::id();
        let _ = latest.reader_slots()[idx].meta.compare_exchange(
            pack_reader_meta(STATE_ACTIVE, pid),
            pack_reader_meta(STATE_CLOSING, 0),
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        unregister_reader_event(&self.latest, self.reader_slot);
    }
}

fn duplicate_handle(publisher: &OwnedHandle, handle: usize) -> Result<OwnedHandle> {
    let mut duplicate = HANDLE::default();
    unsafe {
        DuplicateHandle(
            HANDLE(publisher.as_raw_handle()),
            HANDLE(handle as _),
            GetCurrentProcess(),
            &mut duplicate,
            0,
            false,
            DUPLICATE_SAME_ACCESS,
        )
    }
    .context("duplicating shared capture handle")?;
    Ok(unsafe { OwnedHandle::from_raw_handle(duplicate.0) })
}

fn query_token_info(process: *mut core::ffi::c_void, class: i32) -> Result<Vec<u8>> {
    let mut token = std::ptr::null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 || token.is_null() {
        return Err(Error::from_thread()).context("opening process token");
    }
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut needed = 0u32;
    unsafe { GetTokenInformation(token.as_raw_handle(), class, std::ptr::null_mut(), 0, &mut needed) };
    ensure!(needed > 0, "empty process token information");
    let mut buf = vec![0u8; needed as usize];
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            class,
            buf.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    } == 0
    {
        return Err(Error::from_thread()).context("reading process token information");
    }
    Ok(buf)
}

fn token_integrity_rid(buf: &[u8]) -> Result<u32> {
    ensure!(buf.len() >= size_of::<TOKEN_MANDATORY_LABEL>(), "short token integrity label");
    let label = unsafe { &*buf.as_ptr().cast::<TOKEN_MANDATORY_LABEL>() };
    let count = unsafe { *GetSidSubAuthorityCount(label.Label.Sid) };
    ensure!(count > 0, "empty integrity SID");
    Ok(unsafe { *GetSidSubAuthority(label.Label.Sid, u32::from(count - 1)) })
}

fn verify_capture_publisher_process(publisher: &OwnedHandle) -> Result<()> {
    let self_proc = unsafe { GetCurrentProcess() }.0;
    let self_user_buf = query_token_info(self_proc, TokenUser)?;
    let pub_user_buf = query_token_info(publisher.as_raw_handle(), TokenUser)?;
    ensure!(
        self_user_buf.len() >= size_of::<TOKEN_USER>()
            && pub_user_buf.len() >= size_of::<TOKEN_USER>(),
        "invalid token user buffer"
    );
    let self_user = unsafe { &*self_user_buf.as_ptr().cast::<TOKEN_USER>() };
    let pub_user = unsafe { &*pub_user_buf.as_ptr().cast::<TOKEN_USER>() };
    ensure!(
        unsafe { EqualSid(self_user.User.Sid, pub_user.User.Sid) } != 0,
        "capture publisher user SID mismatch"
    );

    let self_il = token_integrity_rid(&query_token_info(self_proc, TokenIntegrityLevel)?)?;
    let pub_il = token_integrity_rid(&query_token_info(publisher.as_raw_handle(), TokenIntegrityLevel)?)?;
    ensure!(
        pub_il >= self_il,
        "capture publisher integrity level {pub_il} below reader {self_il}"
    );

    let mut path_buf = vec![0u16; 4096];
    let mut len = path_buf.len() as u32;
    if unsafe {
        QueryFullProcessImageNameW(
            publisher.as_raw_handle(),
            PROCESS_NAME_WIN32,
            path_buf.as_mut_ptr(),
            &mut len,
        )
    } == 0
    {
        return Err(Error::from_thread()).context("querying capture publisher image path");
    }
    let pub_exe = std::path::PathBuf::from(String::from_utf16_lossy(&path_buf[..len as usize]));
    let cur_exe = std::env::current_exe().context("resolving current executable path")?;
    let pub_dir = pub_exe
        .parent()
        .and_then(|d| std::fs::canonicalize(d).ok())
        .context("invalid capture publisher directory")?;
    let cur_dir = cur_exe
        .parent()
        .and_then(|d| std::fs::canonicalize(d).ok())
        .context("invalid current executable directory")?;
    ensure!(
        pub_dir == cur_dir,
        "capture publisher directory {} != reader directory {}",
        pub_dir.display(),
        cur_dir.display()
    );
    let pub_name = pub_exe
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let cur_name = cur_exe
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let allowed = matches!(
        pub_name.as_str(),
        "piulink-dxgi-sdr.exe" | "piulink-stream-host.exe"
    ) || (cfg!(test) && pub_name == cur_name);
    ensure!(allowed, "unexpected capture publisher executable: {pub_name}");
    Ok(())
}

impl Reader {
    pub(crate) fn open(adapter: &IDXGIAdapter1, publisher_pid: u32, handles: [usize; HANDLE_COUNT]) -> Result<Self> {
        ensure!(
            publisher_pid != 0 && handles.iter().all(|&handle| handle != 0 && handle != usize::MAX),
            "invalid capture feed"
        );
        let publisher = unsafe {
            OpenProcess(
                PROCESS_DUP_HANDLE | PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                false,
                publisher_pid,
            )
        }
        .context("opening capture publisher")?;
        let publisher = unsafe { OwnedHandle::from_raw_handle(publisher.0) };
        verify_capture_publisher_process(&publisher)?;
        let latest = Latest::map(&duplicate_handle(&publisher, handles[0])?, FILE_MAP_WRITE)?;
        let slot_handles: [usize; MAX_READERS] = handles[SLOT_COUNT + 2..HANDLE_COUNT]
            .try_into()
            .context("invalid reader slot handle count")?;
        let (event, reader_slot) =
            register_reader_event(&publisher, &latest, &slot_handles, handles[1])?;

        let device: ID3D11Device1 = open_device(adapter)?.cast()?;
        let mut textures = Vec::with_capacity(SLOT_COUNT);
        let mut mutexes = Vec::with_capacity(SLOT_COUNT);
        let mut shape = None;
        for &handle in &handles[2..2 + SLOT_COUNT] {
            let duplicate = duplicate_handle(&publisher, handle)?;
            let texture: ID3D11Texture2D =
                unsafe { device.OpenSharedResource1(HANDLE(duplicate.as_raw_handle())) }
                    .context("opening shared capture texture on encoder device")?;
            let desc = description(&texture)?;
            let dimensions = (desc.Width, desc.Height, desc.Format);
            ensure!(
                desc.ArraySize == 1
                    && desc.MipLevels == 1
                    && desc.MiscFlags & SHARED_FLAGS == SHARED_FLAGS
                    && desc.BindFlags & D3D11_BIND_SHADER_RESOURCE.0 as u32 != 0
                    && *shape.get_or_insert(dimensions) == dimensions,
                "invalid shared capture texture"
            );
            mutexes.push(texture.cast()?);
            textures.push(texture);
        }
        let reader = Self {
            publisher,
            latest,
            event,
            reader_slot,
            last_read: Cell::new(0),
            textures,
            mutexes,
        };
        reader.ensure_publisher()?;
        Ok(reader)
    }

    pub(crate) fn event(&self) -> &OwnedHandle {
        &self.event
    }

    pub(crate) fn textures(&self) -> &[ID3D11Texture2D] {
        &self.textures
    }

    fn ensure_publisher(&self) -> Result<()> {
        match unsafe { WaitForSingleObject(HANDLE(self.publisher.as_raw_handle()), 0) } {
            WAIT_TIMEOUT => Ok(()),
            WAIT_OBJECT_0 => bail!("capture publisher exited"),
            _ => Err(Error::from_thread()).context("checking capture publisher"),
        }
    }

    pub(crate) fn read<T>(
        &self,
        wait_ms: u32,
        mut read: impl FnMut(usize) -> Result<T>,
    ) -> Result<Option<T>> {
        for attempt in 0..2 {
            self.ensure_publisher()?;
            let token = self.latest.token().load(Ordering::Acquire);
            if token <= self.last_read.get() {
                return Ok(None);
            }
            let effective_wait = if attempt == 0 { wait_ms.max(1) } else { wait_ms };
            if let Some(value) = self.read_candidate(token, effective_wait, &mut read)? {
                return Ok(Some(value));
            }
        }
        Ok(None)
    }

    fn read_candidate<T>(
        &self,
        token: u64,
        wait_ms: u32,
        read: impl FnOnce(usize) -> Result<T>,
    ) -> Result<Option<T>> {
        let slot = (token & 3) as usize;
        let mutex = self.mutexes.get(slot).context("invalid latest capture slot")?;
        let outcome = access(mutex, wait_ms, || {
            self.ensure_publisher()?;
            if self.latest.token().load(Ordering::Acquire) != token {
                return Ok(None);
            }
            read(slot).map(Some)
        })?;
        let result = match outcome {
            SlotAccess::Acquired(value) => value,
            SlotAccess::Busy => None,
            SlotAccess::Abandoned => {
                self.ensure_publisher()?;
                None
            }
        };
        // A busy, abandoned, or superseded slot can be retried without consuming its token.
        if result.is_some() {
            self.last_read.set(token);
        }
        Ok(result)
    }
}

fn open_device(adapter: &IDXGIAdapter1) -> Result<ID3D11Device> {
    let mut device = None;
    unsafe {
        if D3D11CreateDevice(
            adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )
        .is_err()
        {
            D3D11CreateDevice(
                adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
            .context("creating device on capture adapter")?;
        }
    }
    let device = device.context("missing capture adapter D3D11 device")?;
    super::scheduling::tune(adapter, &device);
    Ok(device)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_USAGE_STAGING,
    };

    #[test]
    #[ignore = "requires a Windows desktop adapter with D3D11 shared textures"]
    fn slow_reader_keeps_its_pixels_while_another_reader_gets_new_frames() -> Result<()> {
        let output = crate::capture_topology::enumerate()?
            .into_iter()
            .next()
            .context("no attached desktop output")?;
        let device = open_device(&output.adapter)?;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 64,
            Height: 64,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let source = super::super::gpu::texture(&device, &desc)?;
        let mut target = None;
        unsafe { device.CreateRenderTargetView(&source, None, Some(&mut target)) }?;
        let target = target.context("missing source view")?;
        let context = unsafe { device.GetImmediateContext() }?;
        let paint = |red: u8| unsafe {
            context.ClearRenderTargetView(&target, &[f32::from(red) / 255., 0., 0., 1.]);
        };

        let mut publisher = Published::new(&source)?;
        let reader = || Reader::open(&output.adapter, std::process::id(), publisher.handles());
        let slow = reader()?;
        let fast = reader()?;
        let sample = |texture: &ID3D11Texture2D| -> Result<u8> {
            let device = unsafe { texture.GetDevice() }?;
            let staging = super::super::gpu::texture(
                &device,
                &D3D11_TEXTURE2D_DESC {
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    ..desc
                },
            )?;
            let context = unsafe { device.GetImmediateContext() }?;
            let mut mapped = Default::default();
            unsafe {
                context.CopyResource(&staging, texture);
                context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
                let pixel = *mapped.pData.cast::<u8>();
                context.Unmap(&staging, 0);
                Ok(pixel)
            }
        };

        assert!(fast.read(0, |_| Ok(()))?.is_none());
        paint(1);
        assert!(publisher.publish(&source, 0)?);
        let slow_slot = slow.read(100, |locked| {
            assert_eq!(sample(&slow.textures()[locked])?, 1);
            for red in 2..=33 {
                paint(red);
                assert!(publisher.publish(&source, 0)?);
                assert_eq!(
                    fast.read(100, |slot| {
                        assert_ne!(slot, locked);
                        sample(&fast.textures()[slot])
                    })?,
                    Some(red)
                );
                assert!(fast
                    .read::<()>(0, |_| panic!("already read this generation"))?
                    .is_none());
            }
            assert_eq!(sample(&slow.textures()[locked])?, 1);
            Ok(locked)
        })?.context("slow reader did not acquire its frame")?;

        // When every slot is held, the publisher drops this update. Releasing
        // the slots lets the next frame reach the fast reader as usual.
        let held = access(&slow.mutexes[slow_slot], 100, || {
            let other = (slow_slot + 1) % SLOT_COUNT;
            access(&slow.mutexes[other], 100, || {
                let last = (other + 1) % SLOT_COUNT;
                access(&slow.mutexes[last], 100, || {
                    paint(34);
                    assert!(!publisher.publish(&source, 0)?);
                    Ok(())
                })?
                .into_option()
                .context("last slot not locked")
            })?
            .into_option()
            .context("second slot not locked")
        })?;
        assert_eq!(held, SlotAccess::Acquired(()));
        paint(35);
        assert!(publisher.publish(&source, 0)?);
        let latest_slot = (fast.latest.token().load(Ordering::Acquire) & 3) as usize;
        access(&slow.mutexes[latest_slot], 100, || {
            assert!(fast
                .read::<()>(0, |_| panic!("busy slot was read"))?
                .is_none());
            Ok(())
        })?
        .into_option()
        .context("latest slot not locked")?;
        assert_eq!(fast.read(100, |slot| sample(&fast.textures()[slot]))?, Some(35));

        paint(36);
        assert!(publisher.publish(&source, 0)?);
        let superseded = fast.latest.token().load(Ordering::Acquire);
        paint(37);
        assert!(publisher.publish(&source, 0)?);
        assert!(fast
            .read_candidate::<()>(superseded, 100, |_| panic!("superseded slot was read"))?
            .is_none());
        assert_eq!(fast.read(100, |slot| sample(&fast.textures()[slot]))?, Some(37));
        Ok(())
    }

    fn test_notifier_pair() -> Result<(OwnedHandle, OwnedHandle, [OwnedHandle; MAX_READERS], Latest, OwnedHandle)> {
        let metadata = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                std::ptr::null(),
                PAGE_READWRITE,
                0,
                size_of::<SharedMetadata>() as u32,
                std::ptr::null(),
            )
        };
        if metadata.is_null() {
            return Err(Error::from_thread()).context("creating test metadata");
        }
        let metadata = unsafe { OwnedHandle::from_raw_handle(metadata) };
        let latest = Latest::map(&metadata, FILE_MAP_WRITE)?;
        let ready = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        if ready.is_null() {
            return Err(Error::from_thread()).context("creating test ready event");
        }
        let ready = unsafe { OwnedHandle::from_raw_handle(ready) };
        let slot_events = create_reader_slot_events()?;
        let publisher = unsafe {
            OpenProcess(PROCESS_DUP_HANDLE | PROCESS_SYNCHRONIZE, false, std::process::id())
        }?;
        let publisher = unsafe { OwnedHandle::from_raw_handle(publisher.0) };
        Ok((metadata, ready, slot_events, latest, publisher))
    }

    fn slot_raw_handles(slot_events: &[OwnedHandle; MAX_READERS]) -> [usize; MAX_READERS] {
        std::array::from_fn(|i| slot_events[i].as_raw_handle() as usize)
    }

    #[test]
    fn multi_reader_wakeup_signals_every_registered_reader() -> Result<()> {
        let (_metadata, ready, slot_events, latest, publisher) = test_notifier_pair()?;
        let slot_handles = slot_raw_handles(&slot_events);
        let mut notifier = ReaderNotifier::new();
        let (event1, slot1) =
            register_reader_event(&publisher, &latest, &slot_handles, ready.as_raw_handle() as usize)?;
        let (event2, slot2) =
            register_reader_event(&publisher, &latest, &slot_handles, ready.as_raw_handle() as usize)?;
        assert!(slot1.is_some());
        assert!(slot2.is_some());
        assert_ne!(slot1, slot2);

        let raw1 = event1.as_raw_handle() as usize;
        let raw2 = event2.as_raw_handle() as usize;
        let t1 = std::thread::spawn(move || unsafe { WaitForSingleObject(HANDLE(raw1 as _), 2_000) });
        let t2 = std::thread::spawn(move || unsafe { WaitForSingleObject(HANDLE(raw2 as _), 2_000) });
        std::thread::sleep(std::time::Duration::from_millis(20));

        notifier.notify(&ready, &slot_events, &latest);

        assert_eq!(t1.join().unwrap(), WAIT_OBJECT_0);
        assert_eq!(t2.join().unwrap(), WAIT_OBJECT_0);

        // Auto-reset per-reader events must not remain signaled after waking.
        assert_eq!(
            unsafe { WaitForSingleObject(HANDLE(event1.as_raw_handle()), 20) },
            WAIT_TIMEOUT
        );
        assert_eq!(
            unsafe { WaitForSingleObject(HANDLE(event2.as_raw_handle()), 20) },
            WAIT_TIMEOUT
        );

        unregister_reader_event(&latest, slot1);
        unregister_reader_event(&latest, slot2);
        notifier.notify(&ready, &slot_events, &latest);
        Ok(())
    }

    #[test]
    fn unregister_reader_frees_slot_for_new_reader() -> Result<()> {
        let (_metadata, ready, slot_events, latest, publisher) = test_notifier_pair()?;
        let slot_handles = slot_raw_handles(&slot_events);
        let mut notifier = ReaderNotifier::new();
        let mut readers = Vec::new();
        for _ in 0..MAX_READERS {
            let (event, slot) =
                register_reader_event(&publisher, &latest, &slot_handles, ready.as_raw_handle() as usize)?;
            assert!(slot.is_some());
            readers.push((event, slot));
        }
        // When all slots are full, a new reader falls back to the shared event.
        let (_fallback_event, fallback_slot) =
            register_reader_event(&publisher, &latest, &slot_handles, ready.as_raw_handle() as usize)?;
        assert!(fallback_slot.is_none());

        // Freeing one slot and letting the publisher reap it allows a new reader to reuse it.
        let (_ev, freed_slot) = readers.pop().unwrap();
        unregister_reader_event(&latest, freed_slot);
        notifier.notify(&ready, &slot_events, &latest);
        let (_reused_event, reused_slot) =
            register_reader_event(&publisher, &latest, &slot_handles, ready.as_raw_handle() as usize)?;
        assert_eq!(reused_slot, freed_slot);

        unregister_reader_event(&latest, reused_slot);
        for (_ev, slot) in readers {
            unregister_reader_event(&latest, slot);
        }
        notifier.notify(&ready, &slot_events, &latest);
        Ok(())
    }

    #[test]
    fn dead_reader_slot_is_reaped_on_notify() -> Result<()> {
        let (_metadata, ready, slot_events, latest, _publisher) = test_notifier_pair()?;
        let mut notifier = ReaderNotifier::new();
        // Simulate a reader process that crashed without unregistering (nonexistent PID).
        let dead_pid = u32::MAX - 3;
        latest.reader_slots()[0]
            .meta
            .store(pack_reader_meta(STATE_ACTIVE, dead_pid), Ordering::Release);

        notifier.notify(&ready, &slot_events, &latest);

        assert_eq!(latest.reader_slots()[0].meta.load(Ordering::Acquire), STATE_FREE);
        Ok(())
    }

    #[test]
    fn verify_capture_publisher_accepts_same_test_process() -> Result<()> {
        let publisher = unsafe {
            OpenProcess(
                PROCESS_DUP_HANDLE | PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                false,
                std::process::id(),
            )
        }?;
        let publisher = unsafe { OwnedHandle::from_raw_handle(publisher.0) };
        verify_capture_publisher_process(&publisher)?;
        Ok(())
    }

    #[test]
    fn classify_acquire_status_distinguishes_abandoned_from_errors() {
        assert_eq!(classify_acquire_status(S_OK), AcquireOutcome::Acquired);
        assert_eq!(
            classify_acquire_status(HRESULT(WAIT_TIMEOUT.0 as i32)),
            AcquireOutcome::Busy
        );
        assert_eq!(
            classify_acquire_status(HRESULT(WAIT_ABANDONED.0 as i32)),
            AcquireOutcome::Abandoned
        );
        assert_eq!(
            classify_acquire_status(HRESULT(0x887A_0005u32 as i32)),
            AcquireOutcome::Error
        );
    }
}
