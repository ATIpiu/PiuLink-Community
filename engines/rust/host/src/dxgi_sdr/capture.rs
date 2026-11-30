use anyhow::{ensure, Context, Result};
use std::{
    ffi::{c_char, c_int, c_void, CString},
    ptr::{null_mut, NonNull},
};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;

// The bundled FFmpeg 8 API owns all graph and frame allocations. Only the
// first public AVFrame field is read, as specified for AV_PIX_FMT_D3D11.
#[repr(C)]
struct Frame {
    data: [*mut c_void; 8],
}
type Handle = *mut c_void;
#[link(name = "avfilter-11", kind = "raw-dylib")]
extern "C" {
    fn avfilter_graph_alloc() -> Handle;
    fn avfilter_graph_free(graph: *mut Handle);
    fn avfilter_get_by_name(name: *const c_char) -> Handle;
    fn avfilter_graph_create_filter(
        ctx: *mut Handle,
        filter: Handle,
        name: *const c_char,
        args: *const c_char,
        opaque: Handle,
        graph: Handle,
    ) -> c_int;
    fn avfilter_graph_config(graph: Handle, log: Handle) -> c_int;
    fn avfilter_link(src: Handle, pad: u32, dst: Handle, dst_pad: u32) -> c_int;
    fn av_buffersink_get_frame(ctx: Handle, frame: *mut Frame) -> c_int;
}
#[link(name = "avutil-60", kind = "raw-dylib")]
extern "C" {
    fn av_frame_alloc() -> *mut Frame;
    fn av_frame_free(frame: *mut *mut Frame);
    fn av_frame_unref(frame: *mut Frame);
}
pub struct Desktop {
    graph: Handle,
    sink: Handle,
    frame: *mut Frame,
}
impl Drop for Desktop {
    fn drop(&mut self) {
        unsafe {
            av_frame_free(&mut self.frame);
            avfilter_graph_free(&mut self.graph);
        }
    }
}
impl Desktop {
    pub fn open(index: u32, rate: &str) -> Result<Self> {
        Self::filter(
            c"ddagrab",
            &format!("output_idx={index}:framerate={rate}:output_fmt=rgbaf16:force_fmt=1"),
        )
    }
    pub fn graphics(monitor: usize, rate: &str, hdr: bool) -> Result<Self> {
        let format = if hdr { "rgbaf16" } else { "bgra" };
        Self::filter(
            c"gfxcapture",
            &format!("hmonitor={monitor}:max_framerate={rate}:output_fmt={format}"),
        )
    }
    fn filter(filter: &std::ffi::CStr, options: &str) -> Result<Self> {
        let mut desktop = unsafe {
            Self {
                graph: avfilter_graph_alloc(),
                sink: null_mut(),
                frame: av_frame_alloc(),
            }
        };
        ensure!(
            !desktop.graph.is_null() && !desktop.frame.is_null(),
            "allocating DXGI capture graph"
        );
        let args = CString::new(options)?;
        unsafe {
            let make = |name: &std::ffi::CStr, args: *const c_char| -> Result<Handle> {
                let filter = NonNull::new(avfilter_get_by_name(name.as_ptr()))
                    .context("missing bundled FFmpeg filter")?;
                let mut ctx = null_mut();
                let err = avfilter_graph_create_filter(
                    &mut ctx,
                    filter.as_ptr(),
                    name.as_ptr(),
                    args,
                    null_mut(),
                    desktop.graph,
                );
                ensure!(
                    err >= 0,
                    "creating {} filter: {err}",
                    name.to_string_lossy()
                );
                Ok(ctx)
            };
            let source = make(filter, args.as_ptr())?;
            desktop.sink = make(c"buffersink", std::ptr::null())?;
            ensure!(
                avfilter_link(source, 0, desktop.sink, 0) >= 0,
                "linking desktop capture"
            );
            let err = avfilter_graph_config(desktop.graph, null_mut());
            ensure!(err >= 0, "configuring FP16 capture: {err}");
        }
        Ok(desktop)
    }
    pub fn next(&mut self) -> Result<(&ID3D11Texture2D, u32)> {
        unsafe {
            av_frame_unref(self.frame);
            let err = av_buffersink_get_frame(self.sink, self.frame);
            ensure!(err >= 0, "acquiring desktop frame: {err}");
            let data = &(*self.frame).data;
            Ok((
                ID3D11Texture2D::from_raw_borrowed(&data[0]).context("no D3D11 capture surface")?,
                (data[1] as usize).try_into()?,
            ))
        }
    }
}
