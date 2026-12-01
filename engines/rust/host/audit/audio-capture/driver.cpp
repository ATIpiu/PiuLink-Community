#include <windows.h>
#include <audioclient.h>
#include <algorithm>
#include <array>
#include <iostream>
#include <string>
#include "wasapi.h"

static unsigned discontinuities = 0, overflows = 0;
#ifdef PINNED_PACKETS
#include "pinned-packets.inc"
#endif
struct QueuedAudio : IAudioCaptureClient {
    std::string event;
    UINT32 frames;
    UINT32 released = 0;
    std::array<float, 64> pcm;
    QueuedAudio(std::string e, UINT32 n) : event(e), frames(n) {
        for (size_t i=0; i<pcm.size(); ++i) pcm[i]=float(i+1);
    }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID,void**) override { return E_NOINTERFACE; }
    ULONG STDMETHODCALLTYPE AddRef() override { return 1; }
    ULONG STDMETHODCALLTYPE Release() override { return 1; }
    HRESULT STDMETHODCALLTYPE GetNextPacketSize(UINT32* out) override {
        if (event=="invalidated") return AUDCLNT_E_DEVICE_INVALIDATED;
        if (event=="query-error") return E_FAIL;
        *out=frames;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE GetBuffer(BYTE** data,UINT32* count,DWORD* flags,UINT64*,UINT64*) override {
        if (event=="read-error") return E_FAIL;
        if (event=="empty") return AUDCLNT_S_BUFFER_EMPTY;
        *count=frames;
        *data=event=="silent" ? nullptr : reinterpret_cast<BYTE*>(pcm.data());
        *flags=event=="silent" ? AUDCLNT_BUFFERFLAGS_SILENT : 0;
        if (event=="discontinuity") *flags |= AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE ReleaseBuffer(UINT32 count) override {
        released += count;
        frames=0;
        return event=="release-error" ? E_FAIL : S_OK;
    }
};

int main(int argc,char** argv) {
#ifdef PINNED_PACKETS
    auto read = pinned_packet;
    auto capacity = pinned_capacity;
#else
    auto dll=LoadLibraryExW(LIBRARY_PATH,nullptr,LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR|LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!dll) return 3;
    auto read=reinterpret_cast<decltype(&pl_wasapi_sample)>(GetProcAddress(dll,READ_SYMBOL));
    if (!read) return 4;
    auto capacity=reinterpret_cast<size_t (*)(size_t,size_t,size_t)>(GetProcAddress(dll,"audit_capacity"));
#endif
    if (argc==5 && std::string(argv[1])=="capacity" && capacity) {
        std::cout<<capacity(std::stoul(argv[2]), std::stoul(argv[3]), std::stoul(argv[4]))<<'\n';
        return 0;
    }
    if (argc!=6) return 2;
    unsigned channels=std::stoul(argv[1]);
    size_t used=std::stoul(argv[2])*channels;
    QueuedAudio audio(argv[3],std::stoul(argv[4]));
    std::array<float,64> buffer{}, out{};
    for(size_t i=0;i<used;++i) buffer[i]=float(-1-int(i));
    out.fill(-100);
    const std::string event(argv[3]);
    HANDLE signal = event == "wait-error" ? nullptr :
        CreateEventW(nullptr, FALSE, event != "unsignaled", nullptr);
    PlWasapi cap{&audio,signal,channels,0,std::string(argv[5])=="1",buffer.data(),8*channels,&used,nullptr,
        [](void*){return false;},[](uint32_t flag){
            if (flag == 1) ++discontinuities;
            if (flag == 2) ++overflows;
        }};
    const auto length=4*channels;
    std::cout<<read(&cap,out.data(),length)<<' '<<used;
    for(size_t i=0;i<length;++i) std::cout<<' '<<out[i];
    for(size_t i=0;i<used;++i) std::cout<<' '<<buffer[i];
    std::cout<<" events "<<discontinuities<<' '<<overflows<<" released "<<audio.released;
    std::cout<<'\n';
    if (signal) CloseHandle(signal);
#ifndef PINNED_PACKETS
    FreeLibrary(dll);
#endif
}
