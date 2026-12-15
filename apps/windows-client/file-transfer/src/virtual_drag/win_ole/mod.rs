#![cfg(windows)]

use windows_sys::core::GUID;

mod clipboard_formats;
mod data_object;
mod drop_source;
mod enum_format_etc;
mod ole_session;
mod stream;

#[allow(unused_imports)]
pub(crate) use clipboard_formats::{
    build_file_group_descriptor_medium, build_origin_marker_medium,
};
pub use clipboard_formats::{
    clipboard_format_file_contents, clipboard_format_file_descriptor_w,
    clipboard_format_virtual_origin, system_clipboard_has_win_virtual_origin,
    system_clipboard_sequence_number,
};
pub use data_object::{create_virtual_file_data_object, ComDataObjectHandle};
pub use ole_session::{
    begin_virtual_file_drag_out, current_os_thread_id, place_virtual_files_on_clipboard,
    spawn_virtual_file_drag_out, OleStaGuard, VirtualFileClipboardSession, VirtualFileDragHandle,
};
pub use stream::create_com_virtual_file_stream;

// Standard COM interface GUIDs.
pub(super) const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
pub(super) const IID_ISEQUENTIALSTREAM: GUID =
    GUID::from_u128(0x0c733a30_2a1c_11ce_ade5_00aa0044773d);
pub(super) const IID_ISTREAM: GUID = GUID::from_u128(0x0000000c_0000_0000_c000_000000000046);
pub(super) const IID_IDATAOBJECT: GUID = GUID::from_u128(0x0000010e_0000_0000_c000_000000000046);
pub(super) const IID_IENUMFORMATETC: GUID =
    GUID::from_u128(0x00000103_0000_0000_c000_000000000046);
pub(super) const IID_IDROPSOURCE: GUID = GUID::from_u128(0x00000121_0000_0000_c000_000000000046);
pub(super) const IID_IDATAOBJECT_ASYNC_CAPABILITY: GUID =
    GUID::from_u128(0x3d8b0590_f691_11d2_8ea9_006097df5bd4);

pub(super) fn guid_eq(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}
