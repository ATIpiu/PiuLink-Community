"""Generate a native differential test with the original Moonlight Annex B parser."""
from pathlib import Path
import sys

source = Path(sys.argv[1]).read_text()
harmony = "isIdrFrameStartAfterPreservedSei" in source
def extract(start, end):
    return source[source.index(start):source.index(end,source.index(start))]

header = """
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <stdlib.h>
#define VIDEO_FORMAT_MASK_H264 1
#define VIDEO_FORMAT_MASK_H265 2
#define LC_ASSERT(x) assert(x)
#define LC_ASSERT_VT(x) ((void)0)
#define BUFFER_TYPE_PICDATA 0
#define BUFFER_TYPE_SPS 1
#define BUFFER_TYPE_PPS 2
#define BUFFER_TYPE_VPS 3
static int NegotiatedVideoFormat;
#define CAPABILITY_PRESERVE_HEVC_SEI 1
static struct { int capabilities; } VideoCallbacks;
typedef struct {unsigned offset,end; bool reference;} Fragment;
extern bool pl_nal_fragment(const char*,uint32_t,bool,Fragment*);
extern uint8_t pl_nal_kind(const char*,uint32_t,bool);
extern uint32_t pl_nal_next(const char*,uint32_t);
extern uint32_t pl_nal_leading(const char*,uint32_t,bool);
extern bool pl_nal_fragment_policy(const char*,uint32_t,bool,bool,Fragment*);
extern uint32_t pl_nal_leading_policy(const char*,uint32_t,bool,bool);
extern bool pl_nal_idr(const char*,uint32_t,bool,bool);
"""
stubs = """
typedef void* PLENTRY_INTERNAL;
static void *nalChainHead,*nalChainTail;
static bool waitingForIdrFrame,waitingForRefInvalFrame,waitingForNextSuccessfulFrame;
static int frameType;
#define FRAME_TYPE_IDR 1
static Fragment expected[32];
static int count;
static void queueFragment(PLENTRY_INTERNAL *entry,char* data,int start,int length) {
    assert(count<32);
    expected[count++]=(Fragment){start,start+length,entry!=NULL};
}
"""
main = """
static unsigned state=20;
static unsigned random_word(void) {state=1664525*state+1013904223;return state;}
int main(void) {
    char data[512];
    for(int preserve=0;preserve<=TEST_HARMONY;preserve++)
    for(int codec=0;codec<2;codec++) {
        NegotiatedVideoFormat=codec?2:1;
        VideoCallbacks.capabilities=preserve?CAPABILITY_PRESERVE_HEVC_SEI:0;
        for(int trial=0;trial<6000;trial++) {
            unsigned n=0;
            int units=1+random_word()%12;
            // Explicit retained metadata, multiple SEIs and parameter sets before a slice.
            bool metadata=(trial%16)==0;
            const int hevc_types[]={35,39,39,32,33,34,19};
            const int avc_types[]={9,6,6,7,8,5};
            if(metadata)units=codec?7:6;
            for(int j=0;j<units;j++) {
                for(unsigned k=0,p=metadata?0:random_word()%4;k<p;k++)data[n++]=0;
                data[n++]=0;data[n++]=0;
                if(random_word()&1)data[n++]=0;
                data[n++]=1;
                unsigned t=random_word()>>(codec?26:27);
                // End on a reference slice so upstream slow-path preconditions hold.
                if(metadata)t=codec?hevc_types[j]:avc_types[j];
                if(j==units-1)t=codec?19:5;
                data[n++]=codec?t<<1:t;
                for(unsigned k=0,m=random_word()%8;k<m;k++)data[n++]=(char)(1+random_word()%255);
            }
            BUFFER_DESC b={data,0,n};
            unsigned advance=pl_nal_leading_policy(data,n,codec,preserve);
            if(!preserve)assert(advance==pl_nal_leading(data,n,codec));
            if(!getAnnexBStartSequence(&b,NULL))skipToNextNal(&b);
            if(isAccessUnitDelimiter(&b))skipToNextNal(&b);
            while(isSeiNal(&b) && !KEEP_SEI(&b))skipToNextNal(&b);
            assert(advance==b.offset);
            bool idr=EXPECTED_IDR(&b);
            assert(pl_nal_idr(data+advance,n-advance,codec,preserve)==idr);
            if(metadata)assert(idr);
            count=0;
            PLENTRY_INTERNAL entry=NULL;
            processAvcHevcRtpPayloadSlow(&b,&entry);
            unsigned cursor=advance;
            for(int i=0;i<count;i++){
                Fragment f;
                assert(pl_nal_fragment_policy(data+cursor,n-cursor,codec,preserve,&f));
                if(!preserve) {
                    Fragment legacy;
                    assert(pl_nal_fragment(data+cursor,n-cursor,codec,&legacy));
                    assert(legacy.offset==f.offset && legacy.end==f.end && legacy.reference==f.reference);
                }
                assert(cursor+f.offset==expected[i].offset && cursor+f.end==expected[i].end &&
                       f.reference==expected[i].reference);
                cursor+=f.end;
            }
            assert(cursor==n);
            for(unsigned cut=0;cut<=n;cut++){
                unsigned off=random_word()%(cut+1);
                BUFFER_DESC part={data,off,cut-off};
                uint8_t kind=pl_nal_kind(data+off,cut-off,codec);
                int flags=getBufferFlags(data+off,cut-off);
                assert(flags==(kind<=3?kind:0));
                skipToNextNalOrEnd(&part);
                assert(pl_nal_next(data+off,cut-off)==part.offset-off);
            }
        }
    }
    printf("%d AVC/HEVC packets matched leading offset, IDR dispatch, fragment boundaries and reference flags.\\n",12000*(1+TEST_HARMONY));
}
"""
policy = ("#define TEST_HARMONY 1\n#define KEEP_SEI(b) shouldPreserveHevcSei(b)\n"
          "#define EXPECTED_IDR(b) (isIdrFrameStart(b) || isIdrFrameStartAfterPreservedSei(b))\n"
          if harmony else "#define TEST_HARMONY 0\n#define KEEP_SEI(b) false\n#define EXPECTED_IDR(b) isIdrFrameStart(b)\n")
Path(sys.argv[2]).write_text(policy + header + extract("typedef struct _BUFFER_DESC","typedef struct _LENTRY_INTERNAL") +
    extract("#define H264_NAL_TYPE(", "void initializeVideoDepacketizer") +
    extract("static bool getAnnexBStartSequence","void validateDecodeUnitForPlayback") +
    extract("static bool isSeqReferenceFrameStart","// Reassemble the frame with") +
    extract("static int getBufferFlags","// As an optimization") + stubs +
    extract("static void processAvcHevcRtpPayloadSlow","// Dumps the decode unit queue") + main)
