#include <stddef.h>
#include <stdio.h>
#include <libavutil/buffer.h>
#include <libavutil/frame.h>
#include <libavutil/hwcontext.h>
#include <libavutil/hwcontext_d3d11va.h>

#define OFFSET(t, f) printf(#t "." #f "=%zu\n", offsetof(t, f))
int main(void) {
    OFFSET(AVBufferRef, data);
    OFFSET(AVHWDeviceContext, hwctx);
    OFFSET(AVHWFramesContext, hwctx);
    OFFSET(AVHWFramesContext, initial_pool_size);
    OFFSET(AVHWFramesContext, format);
    OFFSET(AVHWFramesContext, sw_format);
    OFFSET(AVHWFramesContext, width);
    OFFSET(AVHWFramesContext, height);
    OFFSET(AVD3D11VADeviceContext, device);
    OFFSET(AVD3D11VAFramesContext, BindFlags);
    OFFSET(AVFrame, data);
    OFFSET(AVFrame, linesize);
    return 0;
}
