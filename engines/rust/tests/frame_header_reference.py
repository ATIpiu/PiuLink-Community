"""Generate a differential test using the frame-header reader from a pinned Moonlight tree."""
from pathlib import Path
import sys

source = Path(sys.argv[1]).read_text()
start = source.index("        // Sunshine can provide host processing latency")
end = source.index("        // We only parse H.264 and HEVC", start)
kind_check = "APP_VERSION_AT_LEAST(7, 1, 350) && currentPos.length >= 4"
if source.count(kind_check) != 1:
    raise ValueError("Unexpected pinned frame-type reader")

prelude = r"""
#include <assert.h>
#include <stdbool.h>
#include <stdio.h>
#include <string.h>
#include "piulink_frame_header.h"
#define LC_ASSERT_VT(x) ((void)0)
#define VIDEO_FORMAT_MASK_H264 1
#define VIDEO_FORMAT_MASK_H265 2
#define BYTE_ORDER_LITTLE 0
#define IS_SUNSHINE() (AppVersionQuad[3] < 0)
#define APP_VERSION_AT_LEAST(a,b,c) (AppVersionQuad[0]>(a) || (AppVersionQuad[0]==(a) && (AppVersionQuad[1]>(b) || (AppVersionQuad[1]==(b) && AppVersionQuad[2]>=(c)))))
typedef struct { uint8_t *data; int offset, length; } Buffer;
typedef const uint8_t * BYTE_BUFFER;
static void BbInitializeWrappedBuffer(BYTE_BUFFER *p, uint8_t *data, int offset, int len, int order) { *p=data+offset; }
static void BbGet16(BYTE_BUFFER *p, uint16_t *v) { *v=(*p)[0]+((*p)[1]<<8); }
extern bool pl_read_header(const uint8_t *, uint32_t, const int [4], PlFrameHeader *);

static void compare(uint8_t *data, int len, int AppVersionQuad[4], int NegotiatedVideoFormat) {
    Buffer currentPos = {data,0,len};
    uint32_t frameHeaderSize=0;
    uint16_t frameHostProcessingLatency=0xaaaa, lastPacketPayloadLength=0xaaaa;
"""
verify = r"""
    PlFrameHeader out;
    uint8_t fields=pl_inspect_header(data,len,AppVersionQuad,&out);
    assert((fields & PL_HEADER_KIND) == (has_kind ? PL_HEADER_KIND : 0));
    if(has_kind) assert(out.kind==data[3]);
    assert(((fields & PL_HEADER_LATENCY)?out.latency:0xaaaa)==frameHostProcessingLatency);
    assert((((fields & PL_HEADER_TAIL) && !(NegotiatedVideoFormat & 3))?out.tail:0xaaaa)==lastPacketPayloadLength);
    assert(out.size==frameHeaderSize);
    assert((fields & PL_HEADER_COMPLETE)==(len>=(int)frameHeaderSize?PL_HEADER_COMPLETE:0));
    assert(currentPos.offset==((fields & PL_HEADER_COMPLETE)?out.size:0));
    PlFrameHeader strict={0x55,0x55,0x5555,0x5555};
    assert(pl_read_header(data,len,AppVersionQuad,&strict)==(len>=(int)frameHeaderSize));
    if(fields & PL_HEADER_COMPLETE) {
        assert(strict.size==out.size && strict.kind==out.kind && strict.latency==out.latency && strict.tail==out.tail);
    } else {
        assert(strict.size==0x55 && strict.kind==0x55 && strict.latency==0x5555 && strict.tail==0x5555);
    }
}
int main(void) {
    uint8_t bytes[64]={1,0x23,0xbd,2,0x45,0xfa};
    int versions[][3]={{4,0,0},{5,0,0},{7,1,319},{7,1,320},{7,1,349},{7,1,350},
                       {7,1,414},{7,1,415},{7,1,445},{7,1,446},{7,1,449},{7,1,450},{8,0,0}};
    unsigned count=0;
    for(unsigned v=0;v<sizeof(versions)/sizeof(*versions);v++)
    for(int build=-1;build<=0;build++)
    for(int flag=0;flag<2;flag++)
    for(int type=0;type<6;type++)
    for(int mask=0;mask<=2;mask++)
    for(int len=1;len<=48;len++) {
        int version[]={versions[v][0],versions[v][1],versions[v][2],build};
        bytes[0]=flag?0x81:1;
        bytes[3]=(uint8_t[]){1,2,4,5,104,0}[type];
        compare(bytes,len,version,mask);
        count++;
    }
    printf("%u frame headers matched pinned reader and strict ABI\n",count);
}
"""
Path(sys.argv[2]).write_text(prelude + "bool has_kind = " + kind_check + ";\n" + source[start:end] + verify)
