use std::{
    ffi::c_void,
    fs,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Condvar, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

use uuid::Uuid;

use super::{
    build_origin_marker_bytes, encode_file_descriptor_utf16, ffi, is_own_virtual_clipboard_sequence,
    is_placing_virtual_clipboard, is_virtual_clipboard_origin_format,
    map_virtual_file_error_to_hresult_code, record_virtual_clipboard_sequence,
    sanitize_virtual_file_name, sanitize_virtual_relative_path, serialize_file_group_descriptor_w,
    unix_secs_to_win32_filetime, validate_virtual_file_descriptors, PasteboardPromiseStageCache,
    PasteboardPromiseTreeEntry, RangeReader, VirtualClipboardWriteGuard, VirtualFileDescriptor,
    VirtualFileError, VirtualFileStream, VirtualSeekOrigin, DEFAULT_CHUNK_BYTES,
    DEFAULT_PREFETCH_WINDOW_BYTES, FD_ATTRIBUTES_FLAG, FD_FILESIZE_FLAG, FD_PROGRESSUI_FLAG,
    FD_UNICODE_FLAG, FD_WRITESTIME_FLAG, HRESULT_E_ABORT_CODE, HRESULT_E_INVALIDARG_CODE,
    HRESULT_STG_E_INVALIDFUNCTION_CODE, HRESULT_STG_E_READFAULT_CODE, MAC_PASTEBOARD_FILE_URL_UTI,
    MAC_PASTEBOARD_ORIGIN_UTI, MAC_PASTEBOARD_TRANSIENT_UTI, MAX_VIRTUAL_FILE_NAME_UTF16_UNITS,
    ORIGIN_MARKER_MAGIC, WIN32_FILE_ATTRIBUTE_DIRECTORY, WIN32_FILE_ATTRIBUTE_NORMAL,
    WIN32_FILE_DESCRIPTOR_W_BYTES, WIN_VIRTUAL_CLIPBOARD_ORIGIN_FORMAT,
};

struct MemoryRangeReader {
    files: Vec<Vec<u8>>,
    read_calls: AtomicUsize,
    cancel_calls: AtomicUsize,
}

impl MemoryRangeReader {
    fn new(files: Vec<Vec<u8>>) -> Arc<Self> {
        Arc::new(Self {
            files,
            read_calls: AtomicUsize::new(0),
            cancel_calls: AtomicUsize::new(0),
        })
    }
}

impl RangeReader for MemoryRangeReader {
    fn read_range(
        &self,
        file_index: usize,
        offset: u64,
        len: usize,
    ) -> Result<Vec<u8>, VirtualFileError> {
        self.read_calls.fetch_add(1, Ordering::Relaxed);
        let data = self
            .files
            .get(file_index)
            .ok_or(VirtualFileError::InvalidFileIndex {
                file_index,
                total_files: self.files.len(),
            })?;
        let start = offset as usize;
        if start >= data.len() {
            return Ok(Vec::new());
        }
        let end = start.saturating_add(len).min(data.len());
        Ok(data[start..end].to_vec())
    }

    fn cancel(&self, _file_index: usize) {
        self.cancel_calls.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn path_sanitization_blocks_traversal_and_absolute_paths_and_matches_safe_name() {
    // Blocked traversal & absolute inputs
    for bad in [
        "",
        "   ",
        ".",
        "..",
        "...",
        "../secret.txt",
        "..\\secret.txt",
        "/etc/passwd",
        "\\windows\\system32",
        "\\\\server\\share\\file.txt",
        "C:\\Users\\test.txt",
        "C:file.txt",
        "a\0b.txt",
        "dir/file.txt",
        "dir\\file.txt",
    ] {
        assert!(
            sanitize_virtual_file_name(bad).is_err(),
            "expected single-name rejection for {bad:?}"
        );
    }

    // Blocked relative path inputs
    for bad in [
        "",
        "/abs/path.txt",
        "\\abs\\path.txt",
        "\\\\unc\\share\\a.txt",
        "C:\\Windows\\notepad.exe",
        "C:/Windows/notepad.exe",
        "a/../b.txt",
        "a/./b.txt",
        "a//b.txt",
        "a/b/",
        "a\\b\\",
        "a/\0b.txt",
    ] {
        assert!(
            sanitize_virtual_relative_path(bad, '\\').is_err(),
            "expected relative-path rejection for {bad:?}"
        );
    }

    // Matches `safe_name` illegal-char & Windows reserved device rules
    assert_eq!(sanitize_virtual_file_name("con.txt").unwrap(), "_con.txt");
    assert_eq!(sanitize_virtual_file_name("con .txt").unwrap(), "_con .txt");
    assert_eq!(sanitize_virtual_file_name("LPT².txt ").unwrap(), "_LPT².txt");
    assert_eq!(sanitize_virtual_file_name("COM9").unwrap(), "_COM9");
    assert_eq!(sanitize_virtual_file_name("CLOCK$").unwrap(), "_CLOCK$");
    assert_eq!(
        sanitize_virtual_file_name("a<b>c:d\"e|f?g*h.txt").unwrap(),
        "a_b_c_d_e_f_g_h.txt"
    );

    // Valid nested relative paths
    assert_eq!(
        sanitize_virtual_relative_path("project/src/con.rs", '\\').unwrap(),
        "project\\src\\_con.rs"
    );
    assert_eq!(
        sanitize_virtual_relative_path("project\\empty_dir", '/').unwrap(),
        "project/empty_dir"
    );

    // UTF-16 truncation preserves extension and never splits surrogate pairs
    let long_emoji = format!("{}.bin", "🙌".repeat(200));
    let truncated = sanitize_virtual_file_name(&long_emoji).unwrap();
    assert!(truncated.ends_with(".bin"));
    assert!(truncated.encode_utf16().count() <= MAX_VIRTUAL_FILE_NAME_UTF16_UNITS);
}

#[test]
fn file_group_descriptor_w_encoding_matches_win32_abi_layout() {
    #[cfg(windows)]
    assert_eq!(
        std::mem::size_of::<windows_sys::Win32::UI::Shell::FILEDESCRIPTORW>(),
        WIN32_FILE_DESCRIPTOR_W_BYTES
    );

    let big_size: u64 = (3u64 << 32) | 0x1234_5678;
    let file_desc = VirtualFileDescriptor::new_relative_file("proj/data.bin", big_size)
        .unwrap()
        .with_modified_unix_secs(1_700_000_000);
    let dir_desc = VirtualFileDescriptor::new_directory("proj/empty_dir").unwrap();

    let validated = validate_virtual_file_descriptors(&[file_desc, dir_desc]).unwrap();
    let encoded = serialize_file_group_descriptor_w(&validated);
    assert_eq!(encoded.len(), 4 + 2 * WIN32_FILE_DESCRIPTOR_W_BYTES);

    // cItems == 2
    let c_items = u32::from_le_bytes(encoded[0..4].try_into().unwrap());
    assert_eq!(c_items, 2);

    // Item 0: regular file
    let item0 = &encoded[4..4 + WIN32_FILE_DESCRIPTOR_W_BYTES];
    let flags0 = u32::from_le_bytes(item0[0..4].try_into().unwrap());
    assert_eq!(
        flags0,
        FD_PROGRESSUI_FLAG
            | FD_ATTRIBUTES_FLAG
            | FD_UNICODE_FLAG
            | FD_FILESIZE_FLAG
            | FD_WRITESTIME_FLAG
    );
    let attrs0 = u32::from_le_bytes(item0[36..40].try_into().unwrap());
    assert_eq!(attrs0, WIN32_FILE_ATTRIBUTE_NORMAL);
    let (exp_low, exp_high) = unix_secs_to_win32_filetime(1_700_000_000);
    assert_eq!(u32::from_le_bytes(item0[56..60].try_into().unwrap()), exp_low);
    assert_eq!(u32::from_le_bytes(item0[60..64].try_into().unwrap()), exp_high);
    assert_eq!(u32::from_le_bytes(item0[64..68].try_into().unwrap()), 3);
    assert_eq!(
        u32::from_le_bytes(item0[68..72].try_into().unwrap()),
        0x1234_5678
    );
    let expected_name0 = encode_file_descriptor_utf16("proj\\data.bin");
    for (idx, unit) in expected_name0.iter().enumerate() {
        let got = u16::from_le_bytes(item0[72 + idx * 2..74 + idx * 2].try_into().unwrap());
        assert_eq!(got, *unit);
    }

    // Item 1: directory (no FD_FILESIZE, FILE_ATTRIBUTE_DIRECTORY)
    let item1 = &encoded[4 + WIN32_FILE_DESCRIPTOR_W_BYTES..];
    let flags1 = u32::from_le_bytes(item1[0..4].try_into().unwrap());
    assert_eq!(flags1, FD_PROGRESSUI_FLAG | FD_ATTRIBUTES_FLAG | FD_UNICODE_FLAG);
    assert_eq!(flags1 & FD_FILESIZE_FLAG, 0);
    let attrs1 = u32::from_le_bytes(item1[36..40].try_into().unwrap());
    assert_eq!(attrs1, WIN32_FILE_ATTRIBUTE_DIRECTORY);
    assert_eq!(u32::from_le_bytes(item1[64..68].try_into().unwrap()), 0);
    assert_eq!(u32::from_le_bytes(item1[68..72].try_into().unwrap()), 0);
}

#[test]
fn sliding_window_8mib_prefetch_streams_full_payload_and_bounds_memory() {
    assert_eq!(DEFAULT_PREFETCH_WINDOW_BYTES, 8 * 1024 * 1024);

    // Build a 9 MiB + 123 byte payload (> 8 MiB sliding window) to verify window refill & integrity.
    let total_size: usize = 9 * 1024 * 1024 + 123;
    let payload: Vec<u8> = (0..total_size)
        .map(|i| (i.wrapping_mul(31) & 0xFF) as u8)
        .collect();
    let reader = MemoryRangeReader::new(vec![payload.clone()]);
    let desc = VirtualFileDescriptor::new("large.bin", total_size as u64).unwrap();
    let stream = VirtualFileStream::new(0, desc, Arc::clone(&reader) as Arc<dyn RangeReader>);

    // Pre-read size probe: Seek(0, End) -> Seek(0, Start) must not start prefetch or fail.
    assert_eq!(stream.seek(0, VirtualSeekOrigin::End).unwrap(), total_size as u64);
    assert_eq!(stream.seek(0, VirtualSeekOrigin::Start).unwrap(), 0);
    assert_eq!(reader.read_calls.load(Ordering::Relaxed), 0);

    // Read in 128 KiB steps and verify sliding-window never exceeds 8 MiB + 1 chunk.
    let mut received = Vec::with_capacity(total_size);
    let mut chunk = vec![0u8; 128 * 1024];
    loop {
        let n = stream.read_into(&mut chunk).unwrap();
        if n == 0 {
            break;
        }
        assert!(
            stream.buffered_bytes() <= DEFAULT_PREFETCH_WINDOW_BYTES + DEFAULT_CHUNK_BYTES,
            "buffered bytes {} exceeded sliding window",
            stream.buffered_bytes()
        );
        received.extend_from_slice(&chunk[..n]);
    }
    assert_eq!(received.len(), payload.len());
    assert_eq!(received, payload);
    assert!(stream.is_eof());

    // Dropping after normal EOF must NOT invoke `RangeReader::cancel`.
    drop(stream);
    assert_eq!(reader.cancel_calls.load(Ordering::Relaxed), 0);
}

struct BlockingRangeReader {
    started: Mutex<bool>,
    started_cv: Condvar,
    cancelled: AtomicBool,
    cancel_calls: AtomicUsize,
    unblock_cv: Condvar,
    unblock_mu: Mutex<bool>,
}

impl BlockingRangeReader {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            started: Mutex::new(false),
            started_cv: Condvar::new(),
            cancelled: AtomicBool::new(false),
            cancel_calls: AtomicUsize::new(0),
            unblock_cv: Condvar::new(),
            unblock_mu: Mutex::new(false),
        })
    }

    fn wait_until_read_started(&self) {
        let mut g = self.started.lock().unwrap();
        while !*g {
            g = self.started_cv.wait(g).unwrap();
        }
    }
}

impl RangeReader for BlockingRangeReader {
    fn read_range(
        &self,
        file_index: usize,
        _offset: u64,
        _len: usize,
    ) -> Result<Vec<u8>, VirtualFileError> {
        {
            let mut g = self.started.lock().unwrap();
            *g = true;
            self.started_cv.notify_all();
        }
        let mut g = self.unblock_mu.lock().unwrap();
        while !*g && !self.cancelled.load(Ordering::Acquire) {
            let (ng, _) = self
                .unblock_cv
                .wait_timeout(g, Duration::from_secs(5))
                .unwrap();
            g = ng;
        }
        Err(VirtualFileError::Cancelled { file_index })
    }

    fn cancel(&self, _file_index: usize) {
        self.cancel_calls.fetch_add(1, Ordering::SeqCst);
        self.cancelled.store(true, Ordering::Release);
        *self.unblock_mu.lock().unwrap() = true;
        self.unblock_cv.notify_all();
    }
}

#[test]
fn lock_free_cancellation_wakes_blocked_read_immediately_and_idempotently() {
    let reader = BlockingRangeReader::new();
    let desc = VirtualFileDescriptor::new("slow.bin", 1024 * 1024).unwrap();
    let stream = Arc::new(VirtualFileStream::new(
        7,
        desc,
        Arc::clone(&reader) as Arc<dyn RangeReader>,
    ));
    let cancel_signal = stream.cancel_signal();

    let stream_for_thread = Arc::clone(&stream);
    let join = thread::spawn(move || {
        let mut buf = [0u8; 4096];
        stream_for_thread.read_into(&mut buf)
    });

    reader.wait_until_read_started();
    let start = Instant::now();
    cancel_signal.trigger();
    cancel_signal.trigger(); // Idempotent second trigger
    let res = join.join().unwrap();

    assert!(start.elapsed() < Duration::from_secs(1));
    assert_eq!(res, Err(VirtualFileError::Cancelled { file_index: 7 }));
    assert!(stream.is_cancelled());
    assert_eq!(reader.cancel_calls.load(Ordering::SeqCst), 1);

    // Error -> HRESULT mapping check
    assert_eq!(
        map_virtual_file_error_to_hresult_code(&VirtualFileError::Cancelled { file_index: 7 }),
        HRESULT_E_ABORT_CODE
    );
    assert_eq!(
        map_virtual_file_error_to_hresult_code(&VirtualFileError::UnsupportedSeek {
            file_index: 0,
            current_offset: 0,
            requested_offset: 10
        }),
        HRESULT_STG_E_INVALIDFUNCTION_CODE
    );
    assert_eq!(
        map_virtual_file_error_to_hresult_code(&VirtualFileError::InvalidFileIndex {
            file_index: 9,
            total_files: 1
        }),
        HRESULT_E_INVALIDARG_CODE
    );
    assert_eq!(
        map_virtual_file_error_to_hresult_code(&VirtualFileError::RemoteIo {
            file_index: 0,
            reason: "io".into()
        }),
        HRESULT_STG_E_READFAULT_CODE
    );
}

#[test]
fn origin_marker_and_sequence_ring_suppress_self_loopback() {
    assert_eq!(WIN_VIRTUAL_CLIPBOARD_ORIGIN_FORMAT, "PiuLinkVirtualClipboardOrigin");
    assert_eq!(build_origin_marker_bytes(), *ORIGIN_MARKER_MAGIC);
    assert!(is_virtual_clipboard_origin_format("PiuLinkVirtualClipboardOrigin"));
    assert!(is_virtual_clipboard_origin_format("  piulinkvirtualclipboardorigin "));
    assert!(!is_virtual_clipboard_origin_format("CF_HDROP"));

    assert!(!is_placing_virtual_clipboard());
    {
        let _guard = VirtualClipboardWriteGuard::enter();
        assert!(is_placing_virtual_clipboard());
    }
    assert!(!is_placing_virtual_clipboard());

    let seq = 0x55AA_1234_u64;
    record_virtual_clipboard_sequence(seq);
    assert!(is_own_virtual_clipboard_sequence(seq));
    assert!(!is_own_virtual_clipboard_sequence(0));
}

#[test]
fn mac_pasteboard_promise_cache_declares_transient_and_caches_second_paste() {
    let types = PasteboardPromiseStageCache::declared_pasteboard_types();
    assert_eq!(
        types,
        [
            MAC_PASTEBOARD_FILE_URL_UTI,
            MAC_PASTEBOARD_TRANSIENT_UTI,
            MAC_PASTEBOARD_ORIGIN_UTI,
        ]
    );
    assert_eq!(MAC_PASTEBOARD_TRANSIENT_UTI, "org.nspasteboard.TransientType");
    assert_eq!(MAC_PASTEBOARD_ORIGIN_UTI, "PiuLinkVirtualClipboardOrigin");

    let stage_root = std::env::temp_dir().join(format!("piulink-mac-pb-{}", Uuid::new_v4()));
    let cache = PasteboardPromiseStageCache::new(stage_root.clone());
    let payload = b"hello virtual macOS pasteboard!".to_vec();
    let reader = MemoryRangeReader::new(vec![payload.clone()]);

    let count = cache
        .install_offer(
            42,
            vec!["bundle".to_string()],
            vec![
                PasteboardPromiseTreeEntry {
                    relative_path: "bundle/empty_dir".to_string(),
                    is_dir: true,
                    size_bytes: 0,
                    modified_unix_secs: None,
                    source_file_index: None,
                },
                PasteboardPromiseTreeEntry {
                    relative_path: "bundle/notes.txt".to_string(),
                    is_dir: false,
                    size_bytes: payload.len() as u64,
                    modified_unix_secs: Some(1_700_000_000),
                    source_file_index: Some(0),
                },
            ],
            Arc::clone(&reader) as Arc<dyn RangeReader>,
        )
        .unwrap();
    assert_eq!(count, 1);

    cache.record_own_change_count(99);
    assert!(cache.should_suppress_change_count(99));
    assert!(!cache.should_suppress_change_count(100));

    // First fulfill streams from RangeReader
    let paths1 = cache.fulfill_offer(42).unwrap();
    assert_eq!(paths1.len(), 1);
    assert!(paths1[0].join("empty_dir").is_dir());
    assert_eq!(fs::read(paths1[0].join("notes.txt")).unwrap(), payload);
    let calls_after_first = reader.read_calls.load(Ordering::Relaxed);
    assert!(calls_after_first >= 1);

    // Second fulfill hits cache with 0 additional range reads
    let paths2 = cache.fulfill_offer(42).unwrap();
    assert_eq!(paths2, paths1);
    assert_eq!(reader.read_calls.load(Ordering::Relaxed), calls_after_first);

    // Withdraw cleans up staged files
    cache.cleanup_session_all();
    assert!(!stage_root.exists());
}

#[test]
fn c_abi_virtual_file_entry_points_work_end_to_end() {
    unsafe {
        // 1. Sanitize name & relative path
        let mut out = [0u8; 128];
        let raw = b"con.txt";
        let n = ffi::pl_file_transfer_virtual_sanitize_name(
            raw.as_ptr(),
            raw.len(),
            out.as_mut_ptr(),
            out.len(),
        );
        assert_eq!(&out[..n], b"_con.txt");

        let bad = b"../evil.txt";
        assert_eq!(
            ffi::pl_file_transfer_virtual_sanitize_name(
                bad.as_ptr(),
                bad.len(),
                out.as_mut_ptr(),
                out.len(),
            ),
            0
        );

        let rel = b"dir/sub/file.bin";
        let rn = ffi::pl_file_transfer_virtual_sanitize_relative_path(
            rel.as_ptr(),
            rel.len(),
            b'\\',
            out.as_mut_ptr(),
            out.len(),
        );
        assert_eq!(&out[..rn], b"dir\\sub\\file.bin");

        // 2. Descriptor list & FILEGROUPDESCRIPTORW serialization
        let list = ffi::pl_file_transfer_virtual_descriptor_list_new();
        assert!(!list.is_null());
        let name = b"hello.txt";
        assert_eq!(
            ffi::pl_file_transfer_virtual_descriptor_list_push(
                list,
                name.as_ptr(),
                name.len(),
                12,
                1_700_000_000,
                1,
                0
            ),
            1
        );
        assert_eq!(ffi::pl_file_transfer_virtual_descriptor_list_len(list), 1);

        let req = ffi::pl_file_transfer_virtual_encode_file_group_descriptor_w(
            list,
            std::ptr::null_mut(),
            0,
        );
        assert_eq!(req, 4 + WIN32_FILE_DESCRIPTOR_W_BYTES);
        let mut fgd_buf = vec![0u8; req];
        let written = ffi::pl_file_transfer_virtual_encode_file_group_descriptor_w(
            list,
            fgd_buf.as_mut_ptr(),
            fgd_buf.len(),
        );
        assert_eq!(written, req);
        assert_eq!(u32::from_le_bytes(fgd_buf[0..4].try_into().unwrap()), 1);
        ffi::pl_file_transfer_virtual_descriptor_list_free(list);

        // 3. Sliding-window stream via C ABI callbacks
        struct Ctx {
            data: Vec<u8>,
            cancelled: AtomicBool,
        }
        unsafe extern "C" fn read_cb(
            ctx: *mut c_void,
            _file_index: usize,
            offset: u64,
            dst: *mut u8,
            max_len: usize,
            out_read: *mut usize,
        ) -> i32 {
            let c = &*(ctx.cast::<Ctx>());
            let start = offset as usize;
            if start >= c.data.len() {
                *out_read = 0;
                return 0;
            }
            let end = start.saturating_add(max_len).min(c.data.len());
            let count = end - start;
            std::ptr::copy_nonoverlapping(c.data[start..end].as_ptr(), dst, count);
            *out_read = count;
            0
        }
        unsafe extern "C" fn cancel_cb(ctx: *mut c_void, _file_index: usize) {
            let c = &*(ctx.cast::<Ctx>());
            c.cancelled.store(true, Ordering::SeqCst);
        }

        let mut ctx = Ctx {
            data: b"0123456789ABCDEF".to_vec(),
            cancelled: AtomicBool::new(false),
        };
        let stream = ffi::pl_file_transfer_virtual_stream_open(
            0,
            name.as_ptr(),
            name.len(),
            ctx.data.len() as u64,
            0,
            0,
            64 * 1024,
            Some(read_cb),
            Some(cancel_cb),
            (&mut ctx as *mut Ctx).cast::<c_void>(),
        );
        assert!(!stream.is_null());

        let mut pos = 0u64;
        assert_eq!(ffi::pl_file_transfer_virtual_stream_seek(stream, 0, 2, &mut pos), 0);
        assert_eq!(pos, 16);
        assert_eq!(ffi::pl_file_transfer_virtual_stream_seek(stream, 0, 0, &mut pos), 0);
        assert_eq!(pos, 0);

        let mut read_buf = [0u8; 32];
        let mut got = 0usize;
        assert_eq!(
            ffi::pl_file_transfer_virtual_stream_read(
                stream,
                read_buf.as_mut_ptr(),
                read_buf.len(),
                &mut got
            ),
            0
        );
        assert_eq!(&read_buf[..got], b"0123456789ABCDEF");
        ffi::pl_file_transfer_virtual_stream_close(stream);
        assert!(!ctx.cancelled.load(Ordering::SeqCst));
    }
}

#[cfg(windows)]
#[test]
fn windows_com_data_object_and_async_cap_and_istream_roundtrip() {
    use super::win_ole::{
        clipboard_format_file_contents, clipboard_format_file_descriptor_w,
        clipboard_format_virtual_origin, create_virtual_file_data_object, OleStaGuard,
    };
    use windows_sys::{
        core::{BOOL, GUID, HRESULT},
        Win32::{
            Foundation::{GlobalFree, S_FALSE, S_OK},
            System::{
                Com::{DVASPECT_CONTENT, FORMATETC, STGMEDIUM, TYMED_HGLOBAL, TYMED_ISTREAM},
                Memory::{GlobalLock, GlobalUnlock},
                Ole::ReleaseStgMedium,
            },
        },
    };

    let _sta = OleStaGuard::enter().expect("STA init");
    let payload = vec![0xABu8; 200 * 1024];
    let reader = MemoryRangeReader::new(vec![payload.clone()]);
    let files = vec![
        VirtualFileDescriptor::new("demo.bin", payload.len() as u64).unwrap(),
        VirtualFileDescriptor::new_directory("empty_sub").unwrap(),
    ];
    let data_obj = create_virtual_file_data_object(
        files,
        Arc::clone(&reader) as Arc<dyn RangeReader>,
        true,
    )
    .unwrap();

    let cf_desc = clipboard_format_file_descriptor_w().unwrap();
    let cf_contents = clipboard_format_file_contents().unwrap();
    let cf_origin = clipboard_format_virtual_origin().unwrap();
    assert_ne!(cf_desc, 0);
    assert_ne!(cf_contents, 0);
    assert_ne!(cf_origin, 0);

    // Call IDataObject::GetData for origin marker, FILEGROUPDESCRIPTORW, and IStream.
    #[repr(C)]
    struct IDataObjectVtbl {
        qi: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        get_data: unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut STGMEDIUM) -> HRESULT,
    }
    #[repr(C)]
    struct IAsyncCapVtbl {
        qi: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        set_async_mode: unsafe extern "system" fn(*mut c_void, BOOL) -> HRESULT,
        get_async_mode: unsafe extern "system" fn(*mut c_void, *mut BOOL) -> HRESULT,
    }
    #[repr(C)]
    struct IStreamVtbl {
        qi: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        read: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, *mut u32) -> HRESULT,
    }

    unsafe {
        let raw = data_obj.as_raw();
        let vtbl = *(raw.cast::<*const IDataObjectVtbl>());

        // 1. QueryInterface for IDataObjectAsyncCapability & verify GetAsyncMode == TRUE
        let iid_async = GUID::from_u128(0x3d8b0590_f691_11d2_8ea9_006097df5bd4);
        let mut async_ptr: *mut c_void = std::ptr::null_mut();
        assert_eq!(((*vtbl).qi)(raw, &iid_async, &mut async_ptr), S_OK);
        assert!(!async_ptr.is_null());
        let async_vtbl = *(async_ptr.cast::<*const IAsyncCapVtbl>());
        let mut is_async: BOOL = 0;
        assert_eq!(((*async_vtbl).get_async_mode)(async_ptr, &mut is_async), S_OK);
        assert_eq!(is_async, 1);
        ((*async_vtbl).release)(async_ptr);

        // 2. GetData(PiuLinkVirtualClipboardOrigin) returns 8-byte PIULVCLP magic
        let fmt_origin = FORMATETC {
            cfFormat: cf_origin,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT,
            lindex: -1,
            tymed: TYMED_HGLOBAL as u32,
        };
        let mut med_origin: STGMEDIUM = std::mem::zeroed();
        assert_eq!(((*vtbl).get_data)(raw, &fmt_origin, &mut med_origin), S_OK);
        let locked = GlobalLock(med_origin.u.hGlobal).cast::<u8>();
        assert!(!locked.is_null());
        let magic = std::slice::from_raw_parts(locked, 8);
        assert_eq!(magic, ORIGIN_MARKER_MAGIC);
        GlobalUnlock(med_origin.u.hGlobal);
        let _ = GlobalFree(med_origin.u.hGlobal);

        // 3. GetData(CFSTR_FILECONTENTS, lindex = 0) returns readable IStream
        let fmt_stream = FORMATETC {
            cfFormat: cf_contents,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT,
            lindex: 0,
            tymed: TYMED_ISTREAM as u32,
        };
        let mut med_stream: STGMEDIUM = std::mem::zeroed();
        assert_eq!(((*vtbl).get_data)(raw, &fmt_stream, &mut med_stream), S_OK);
        let pstm = med_stream.u.pstm;
        assert!(!pstm.is_null());
        let stm_vtbl = *(pstm.cast::<*const IStreamVtbl>());
        let mut out = Vec::new();
        let mut chunk = vec![0u8; 32 * 1024];
        loop {
            let mut n = 0u32;
            let hr = ((*stm_vtbl).read)(
                pstm,
                chunk.as_mut_ptr().cast::<c_void>(),
                chunk.len() as u32,
                &mut n,
            );
            out.extend_from_slice(&chunk[..n as usize]);
            if hr == S_FALSE || n == 0 {
                break;
            }
            assert_eq!(hr, S_OK);
        }
        assert_eq!(out, payload);
        ReleaseStgMedium(&mut med_stream);
    }
}
