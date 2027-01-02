"use strict";
(() => {
  const el = id => document.getElementById(id);
  const SESSION_HASH_KEY = "piulink.web.roomHash";
  let rawHash = location.hash;
  if (rawHash) {
    try { sessionStorage.setItem(SESSION_HASH_KEY, rawHash); } catch {}
    history.replaceState(null, "", location.pathname);
  } else {
    try { rawHash = sessionStorage.getItem(SESSION_HASH_KEY) || ""; } catch {}
  }
  let match = /^#([0-9a-f]{64})\.([0-9a-f]{64})(\.present)?$/.exec(rawHash);
  const presentation = Boolean(match?.[3]);
  const status = message => { el("status").textContent = message; };
  const bytes = hex => Uint8Array.from(hex.match(/../g), x => parseInt(x, 16));
  const hex = data => Array.from(new Uint8Array(data), x => x.toString(16).padStart(2, "0")).join("");
  const pause = ms => new Promise(resolve => setTimeout(resolve, ms));
  let pc, channel, stopped = false, frame, pendingImage = null, decoding = false;
  let cancelOffer, pendingRelease, sessionGen = 0, connectTimer = null;
  let grant = "", requestPending = false, voiceSender, microphone, callGeneration = 0;
  let lastChat = -Infinity, invalidFrames = 0, disconnectArmedUntil = 0, disconnectArmTimer = null;
  const screen = el("screen");
  function resetDisconnectPrompt() {
    disconnectArmedUntil = 0;
    if (disconnectArmTimer !== null) { clearTimeout(disconnectArmTimer); disconnectArmTimer = null; }
    const btn = el("disconnect");
    if (btn) btn.textContent = "断开";
  }
  function selectControl(token, pending = false) {
    if (grant !== token) pendingRelease = undefined;
    grant = token; requestPending = pending;
    el("textForm").hidden = !grant;
    el("requestControl").hidden = !!grant;
    el("requestControl").disabled = requestPending;
    el("modeStatus").textContent = grant ? "已获得控制" : pending ? "等待主机授权控制" : "仅观看";
    screen.toggleAttribute("data-view", !grant);
    screen.setAttribute("aria-label", grant ? "远程桌面，点击后使用键盘和鼠标" : "演示画面，仅观看");
  }
  if (presentation) {
    el("lobbyTitle").textContent = "加入远程演示";
    el("lobbyDetail").textContent = "请与演示者核对确认码。加入后可观看屏幕、通话和聊天，也可以单独申请控制权。";
    el("sessionTitle").textContent = "PiuLink · 远程演示";
    for (const id of ["chat", "voice", "modeStatus"]) el(id).hidden = false;
    selectControl("");
  }
  function send(data) {
    if (channel?.readyState !== "open" || channel.bufferedAmount >= 65536) return false;
    channel.send(JSON.stringify(data));
    return true;
  }
  function sendInput(data) {
    if (presentation && !grant) return false;
    if (pendingRelease && !flushRelease()) return false;
    if (send(presentation ? {...data, grant} : data)) return true;
    if (channel?.readyState === "open" && ["keyup", "up", "release"].includes(data.type)) {
      pendingRelease = presentation ? {type:"release", grant} : {type:"release"};
    }
    return false;
  }
  function flushRelease() {
    if (!pendingRelease || !send(pendingRelease)) return false;
    pendingRelease = undefined;
    return true;
  }
  function playHostAudio() {
    const audio = el("callAudio");
    if (!audio.srcObject || stopped) return;
    audio.play().catch(() => {
      if (stopped || !audio.srcObject) return;
      audio.hidden = false;
      audio.controls = true;
      el("voiceStatus").textContent = "请点击音频播放键收听主机声音。";
    });
  }
  function leaveCall() {
    callGeneration++;
    microphone?.stop(); microphone = null;
    voiceSender?.replaceTrack(null).catch(() => {});
    el("voice").textContent = "加入通话";
  }
  function addChat(author, text) {
    const list = el("messages"), row = document.createElement("li");
    row.textContent = author + " · " + text;
    list.append(row);
    if (list.children.length > 100) list.firstElementChild.remove();
    list.scrollTop = list.scrollHeight;
  }
  function end(message, terminal = true) {
    if (stopped) return;
    if (terminal) clearRoomHash();
    sendInput({type:"release"});
    stopped = true;
    sessionGen++;
    resetDisconnectPrompt();
    if (document.fullscreenElement) { try { document.exitFullscreen?.()?.catch?.(() => {}); } catch {} }
    if (connectTimer !== null) { clearTimeout(connectTimer); connectTimer = null; }
    cancelOffer?.();
    cancelOffer = undefined;
    pendingRelease = undefined;
    if (presentation) {
      leaveCall();
      selectControl("");
      el("callAudio").pause();
      el("callAudio").srcObject = null;
      el("callAudio").hidden = true;
      el("voiceStatus").textContent = "";
    }
    const oldChannel = channel; channel = null;
    if (oldChannel) {
      oldChannel.onopen = null;
      oldChannel.onmessage = null;
      oldChannel.onclose = null;
      oldChannel.onbufferedamountlow = null;
      try { oldChannel.close(); } catch {}
    }
    const oldPc = pc; pc = null;
    voiceSender = null;
    if (oldPc) {
      oldPc.onconnectionstatechange = null;
      oldPc.ontrack = null;
      for (const sender of oldPc.getSenders?.() || []) {
        try { sender.track?.stop(); } catch {}
      }
      for (const receiver of oldPc.getReceivers?.() || []) {
        try { receiver.track?.stop(); } catch {}
      }
      try { oldPc.close(); } catch {}
    }
    frame = null; pendingImage = null;
    screen.width = 1; el("session").hidden = true; el("lobby").hidden = false;
    el("cancelConnect").hidden = true;
    el("connect").disabled = !match;
    el("code").textContent = ""; status(message);
  }
  function clearRoomHash() {
    rawHash = "";
    match = null;
    el("connect").disabled = true;
    try { sessionStorage.removeItem(SESSION_HASH_KEY); } catch {}
  }
  async function receive(event) {
    if (stopped) return;
    if (typeof event.data === "string") {
      const head = JSON.parse(event.data);
      if (head.kind === "error") {
        const msg = head.value === "message_too_large"
          ? "输入或消息内容过长，已被主机忽略。"
          : "主机忽略了一条无效的控制消息。";
        const notice = el("voiceStatus");
        if (notice) notice.textContent = msg;
        status(msg);
        return;
      }
      if (presentation && head.kind === "chat" && typeof head.value === "string") {
        invalidFrames = 0;
        addChat("主机", head.value); return;
      }
      if (presentation && head.kind === "control" && (head.value === "" || /^[a-f0-9]{32}$/.test(head.value))) {
        invalidFrames = 0;
        selectControl(head.value); return;
      }
      if (!Number.isInteger(head.size) || head.size < 1 || head.size > 524288) throw Error("画面数据无效。");
      frame = {size:head.size, received:0, parts:[]}; return;
    }
    if (!frame || event.data.byteLength > 16384) throw Error("画面数据无效。");
    frame.received += event.data.byteLength;
    if (frame.received > frame.size) throw Error("画面数据无效。");
    frame.parts.push(event.data);
    if (frame.received !== frame.size) return;
    pendingImage = new Blob(frame.parts, {type:"image/jpeg"}); frame = null;
    invalidFrames = 0;
    if (decoding) return;
    decoding = true;
    try {
      while (!stopped && pendingImage) {
        const next = pendingImage;
        pendingImage = null;
        const image = await createImageBitmap(next);
        try {
          if (stopped) return;
          if (screen.width !== image.width || screen.height !== image.height) { screen.width=image.width; screen.height=image.height; }
          screen.getContext("2d").drawImage(image, 0, 0);
          if (el("session").hidden) { el("lobby").hidden=true; el("session").hidden=false; screen.focus(); }
        } finally { image.close(); }
      }
    } finally { decoding = false; }
  }
  async function loadIceServers(room) {
    const fallback = [{urls:["stun:" + location.hostname + ":3478", "stun:piulink.atipiu.org:3478"]}];
    try {
      const res = await fetch("./web/v1/ice", {cache:"no-store", redirect:"error", referrerPolicy:"no-referrer",
        headers:{"Authorization":"Bearer "+room}, signal:AbortSignal.timeout(3000)});
      if (res.status === 404) return null;
      if (res.ok) {
        const data = await res.json();
        if (Array.isArray(data?.iceServers) && data.iceServers.length > 0) return data.iceServers;
      }
    } catch {}
    return fallback;
  }
  async function connect() {
    if (!match || el("connect").disabled) return;
    if (connectTimer !== null) { clearTimeout(connectTimer); connectTimer = null; }
    stopped = false;
    invalidFrames = 0;
    pendingRelease = undefined;
    frame = null;
    pendingImage = null;
    const gen = ++sessionGen;
    const isStale = () => stopped || gen !== sessionGen;
    el("connect").disabled = true;
    el("cancelConnect").hidden = false;
    status("WebRTC 直连 · 正在准备安全连接…");
    const [_, room, secret, suffix = ""] = match, id = hex(crypto.getRandomValues(new Uint8Array(32)));
    const key = await crypto.subtle.importKey("raw", bytes(secret), {name:"HMAC",hash:"SHA-256"}, false, ["sign","verify"]);
    if (isStale()) return;
    const payload = (role,sdp) => new TextEncoder().encode("piulink-web-1\n"+role+suffix+"\n"+id+"\n"+sdp);
    async function signal(body) {
      const res=await fetch("./web/v1/connect",{method:"POST",cache:"no-store",redirect:"error",referrerPolicy:"no-referrer",
        headers:{"Authorization":"Bearer "+room,"Content-Type":"application/json"},body:JSON.stringify(body),signal:AbortSignal.timeout(8000)});
      if (!res.ok) {
        if (res.status === 404) clearRoomHash();
        throw Error(res.status===404?"邀请已关闭或过期，请向 Host 索取新链接。":res.status===409?"该邀请已有请求，请让 Host 重新开启网页访问。":"打洞服务暂不可用。");
      }
      return res.json();
    }
    const iceServers = await loadIceServers(room);
    if (isStale()) return;
    if (!iceServers) {
      end("邀请已关闭或过期，请向 Host 索取新链接。");
      return;
    }
    const currentPc = new RTCPeerConnection({iceServers});
    pc = currentPc;
    if (presentation) {
      voiceSender = currentPc.addTransceiver("audio", {direction:"sendrecv"}).sender;
      currentPc.ontrack = event => {
        if (isStale()) return;
        if (event.track.kind !== "audio") return;
        el("callAudio").srcObject = new MediaStream([event.track]);
        playHostAudio();
      };
    }
    const currentChannel = currentPc.createDataChannel("desktop",{ordered:true});
    channel = currentChannel;
    currentChannel.binaryType="arraybuffer";
    currentChannel.bufferedAmountLowThreshold = 32768;
    currentChannel.onbufferedamountlow = flushRelease;
    currentChannel.onopen=()=>{if(!isStale() && el("session").hidden) status("WebRTC 直连 · 已连接，正在等待首帧…");};
    currentChannel.onmessage=e=>{
      if (isStale()) return;
      return receive(e).catch(err => {
        frame = null;
        invalidFrames++;
        console.warn("web-session dropped malformed frame:", err);
        if (invalidFrames >= 5) {
          end("连续收到无效画面数据，请重新连接。");
        }
      });
    };
    currentChannel.onclose=()=>{if(!isStale()) end("网页访问已结束，请向 Host 索取新链接。");};
    currentPc.onconnectionstatechange=()=>{
      if (isStale()) return;
      if (currentPc.connectionState==="failed") end("没有建立可用的直连路径。");
      if (presentation && currentPc.connectionState==="disconnected") selectControl("");
    };
    status("WebRTC 直连 · 正在收集候选地址…");
    const offer = await currentPc.createOffer();
    if (isStale()) return;
    await currentPc.setLocalDescription(offer);
    const gather=Date.now()+5500;
    while (!isStale() && currentPc.iceGatheringState!=="complete" && Date.now()<gather) await pause(100);
    if (isStale()) return;
    const sdp=currentPc.localDescription.sdp, mac=hex(await crypto.subtle.sign("HMAC",key,payload("offer",sdp)));
    if (isStale()) return;
    status("WebRTC 直连 · 正在向主机提交连接请求…");
    const cancelRequest = () => fetch("./web/v1/connect", {method:"POST", cache:"no-store", redirect:"error",
      referrerPolicy:"no-referrer", keepalive:true, headers:{"Authorization":"Bearer "+room,"Content-Type":"application/json"},
      body:JSON.stringify({action:"cancel",id})}).catch(()=>{});
    cancelOffer = cancelRequest;
    let response=await signal({action:"offer",id,description:{sdp,mac}});
    if (isStale()) { cancelRequest(); return; }
    el("code").textContent=id.slice(0,6).toUpperCase();
    status(presentation ? "等待主机核对确认码并允许观看…" : "等待 Host 确认此码并允许键鼠控制…");
    const deadline=Date.now()+65000;
    let pollDelayMs = 900;
    const waitPoll = () => new Promise(resolve => {
      const waitMs = document.hidden ? Math.max(pollDelayMs, 2500) : pollDelayMs;
      const timer = setTimeout(done, waitMs);
      const onVis = () => { if (!document.hidden) done(); };
      function done() {
        clearTimeout(timer);
        document.removeEventListener("visibilitychange", onVis);
        resolve();
      }
      document.addEventListener("visibilitychange", onVis);
    });
    while (!isStale() && response.action==="waiting" && Date.now()<deadline) {
      await waitPoll();
      pollDelayMs = Math.min(2400, Math.round(pollDelayMs * 1.25));
      if (!isStale()) response=await signal({action:"poll",id});
    }
    if (isStale()) return;
    if (response.action==="reject") throw Error("Host 已拒绝或取消本次请求。");
    if (response.id!==id || response.action!=="answer") throw Error("等待确认超时，请让 Host 重新生成邀请。");
    cancelOffer = undefined;
    const answer=response.description;
    if (!/^[a-f0-9]{64}$/.test(answer.mac) || !await crypto.subtle.verify("HMAC",key,bytes(answer.mac),payload("answer",answer.sdp)))
      throw Error("Host 身份校验失败。");
    if (isStale()) return;
    status("WebRTC 直连 · 主机已允许，正在协商传输…");
    await currentPc.setRemoteDescription({type:"answer",sdp:answer.sdp});
    connectTimer = setTimeout(()=>{connectTimer=null;if(!isStale() && el("session").hidden)end("未收到桌面画面，请检查两端网络并重新生成邀请。");},22000);
  }
  function pointer(e,type) {
    if (!e.isPrimary) return;
    const r=screen.getBoundingClientRect(), clamp=n=>Math.max(0,Math.min(1,n));
    sendInput({type,x:clamp((e.clientX-r.left)/r.width),y:clamp((e.clientY-r.top)/r.height),button:e.button});
  }
  screen.onpointerdown=e=>{
    if ((presentation&&!grant) || !e.isPrimary) return;
    if (e.pointerType === "mouse") e.preventDefault();
    const activeTag = document.activeElement?.tagName;
    if (activeTag !== "INPUT" && activeTag !== "TEXTAREA") screen.focus();
    try { screen.setPointerCapture(e.pointerId); } catch {}
    pointer(e,"down");
  };
  screen.onpointermove=e=>pointer(e,"move");screen.onpointerup=e=>pointer(e,"up");
  screen.onpointercancel=()=>sendInput({type:"release"});screen.oncontextmenu=e=>{if(!presentation||grant)e.preventDefault();};
  screen.addEventListener("wheel",e=>{if(presentation&&!grant)return;e.preventDefault();sendInput({type:"wheel",delta:Math.sign(-e.deltaY)});},{passive:false});
  for(const type of ["keydown","keyup"]) screen.addEventListener(type,e=>{
    const active = document.activeElement;
    if (active && active !== screen && ["INPUT","TEXTAREA","BUTTON","SELECT"].includes(active.tagName)) return;
    if((presentation&&!grant)||e.isComposing||e.key==="Process"||e.keyCode===229)return;
    if(e.code==="F11"&&!e.ctrlKey&&!e.altKey&&!e.shiftKey&&!e.metaKey)return;
    e.preventDefault();sendInput({type,code:e.code});
  });
  screen.onblur=()=>sendInput({type:"release"});window.addEventListener("blur",()=>sendInput({type:"release"}));
  el("textForm").onsubmit=e=>{
    e.preventDefault();
    const input=el("text");
    if (input.value && sendInput({type:"text",text:input.value})) {
      input.value="";
      screen.focus();
    }
  };
  el("requestControl").onclick=()=>{if (!grant && !requestPending && send({type:"request-control"})) selectControl("", true);};
  el("chatForm").onsubmit=e=>{
    e.preventDefault();
    const input=el("chatText"), text=input.value.trim(), now=performance.now();
    if (text && now-lastChat>=300 && send({type:"chat", text})) { lastChat=now; addChat("我", text); input.value=""; }
  };
  el("voice").onclick=async()=>{
    if (microphone) { leaveCall(); return; }
    const generation = ++callGeneration, button=el("voice");
    button.disabled=true;
    try {
      playHostAudio();
      const stream=await navigator.mediaDevices.getUserMedia({audio:{echoCancellation:true,noiseSuppression:true}});
      const track=stream.getAudioTracks()[0];
      if (stopped || generation !== callGeneration) { track.stop(); return; }
      microphone=track;
      await voiceSender.replaceTrack(track);
      if (stopped || generation !== callGeneration) return;
      button.textContent="退出通话";
      el("voiceStatus").textContent="";
    } catch {
      leaveCall();
      if (!stopped) el("voiceStatus").textContent="无法使用麦克风，请检查浏览器权限。";
    } finally { button.disabled=false; }
  };
  const fullscreenBtn = el("fullscreen");
  if (fullscreenBtn) {
    const syncFullscreenLabel = () => {
      fullscreenBtn.textContent = document.fullscreenElement ? "退出全屏" : "全屏";
    };
    document.addEventListener?.("fullscreenchange", syncFullscreenLabel);
    fullscreenBtn.onclick = () => {
      if (document.fullscreenElement) {
        try { document.exitFullscreen?.()?.catch?.(() => {}); } catch {}
      } else {
        const target = el("session")?.requestFullscreen ? el("session") : screen;
        try { target?.requestFullscreen?.()?.catch?.(() => {}); } catch {}
      }
    };
  }
  el("cancelConnect").onclick=()=>{
    end("已取消连接。要再次连接，请向主机索取新链接。");
  };
  el("disconnect").onclick=()=>{
    const now = Date.now();
    if (disconnectArmedUntil > now || typeof window.confirm !== "function") {
      resetDisconnectPrompt();
      clearRoomHash();
      end("你已断开连接。");
      return;
    }
    if (window.confirm("确认断开当前远程桌面连接吗？")) {
      resetDisconnectPrompt();
      clearRoomHash();
      end("你已断开连接。");
      return;
    }
    disconnectArmedUntil = now + 4000;
    const btn = el("disconnect");
    if (btn) btn.textContent = "再次点击断开";
    if (disconnectArmTimer !== null) clearTimeout(disconnectArmTimer);
    disconnectArmTimer = setTimeout(resetDisconnectPrompt, 4000);
  };window.addEventListener("pagehide",()=>end("已断开。"));
  if (!match || !window.isSecureContext || !window.RTCPeerConnection || !window.crypto?.subtle) {
    el("connect").disabled=true;status(match?"请使用支持 WebRTC 的现代 HTTPS 浏览器。":"请打开 Host 生成的完整网页访问链接。");
  } else el("connect").onclick=()=>connect().catch(e=>end(e?.message || "连接失败，请重试。", !match || Boolean(cancelOffer || pc?.remoteDescription)));
})();
