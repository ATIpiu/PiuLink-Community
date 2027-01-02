const test = require("node:test");
const assert = require("node:assert/strict");
const { webcrypto } = require("node:crypto");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const vm = require("node:vm");

test("expired ICE invitation clears storage and cannot submit an offer", async () => {
  const nodes = new Map();
  function element(id) {
    if (!nodes.has(id)) nodes.set(id, {addEventListener() {}});
    return nodes.get(id);
  }
  let calls = 0, stored;
  class Peer { constructor(){ throw Error("unexpected offer"); } }
  vm.runInNewContext(readFileSync(join(__dirname, "web.js"), "utf8"), {
    window: {isSecureContext:true, RTCPeerConnection:Peer, crypto:webcrypto, addEventListener(){}},
    document: {getElementById:element}, history: {replaceState(){}},
    location: {hash:"#"+ "0".repeat(64)+"."+ "1".repeat(64), pathname:"/", hostname:"localhost"},
    sessionStorage: {setItem(k,v){stored=v;},removeItem(){stored=null;}},
    fetch: async () => { calls++; return {status:404,ok:false}; },
    crypto:webcrypto, RTCPeerConnection:Peer, TextEncoder, AbortSignal,
  });
  await element("connect").onclick();
  assert.equal(stored,null);
  assert.equal(element("connect").disabled,true);
  await element("connect").onclick();
  assert.equal(calls,1);
});

test("slow image decode paints the current frame then the newest queued frame", async () => {
  const elements = new Map();
  const painted = [], closed = [], decodes = [];
  function element(id) {
    if (!elements.has(id)) elements.set(id, {
      hidden: true, addEventListener() {}, focus() {},
      getContext: () => ({drawImage: image => painted.push(image.number)}),
    });
    return elements.get(id);
  }
  const channel = {};
  let ready;
  const connected = new Promise(resolve => { ready = resolve; });
  class Peer {
    createDataChannel() { return channel; }
    createOffer() { ready(); return new Promise(() => {}); }
    close() {}
  }
  const window = {isSecureContext: true, RTCPeerConnection: Peer, crypto: webcrypto, addEventListener() {}};
  vm.runInNewContext(readFileSync(join(__dirname, "web.js"), "utf8"), {
    window, document: {getElementById: element}, history: {replaceState() {}},
    location: {hash: "#" + "0".repeat(64) + "." + "1".repeat(64), pathname: "/", hostname: "localhost"},
    crypto: webcrypto, RTCPeerConnection: Peer, Blob, TextEncoder, Date, setTimeout,
    createImageBitmap: async blob => {
      const number = new Uint8Array(await blob.arrayBuffer())[0];
      await new Promise(resolve => decodes.push(resolve));
      return {number, width: 1, height: 1, close: () => closed.push(number)};
    },
  });
  element("connect").onclick();
  await connected;
  const frame = number => {
    channel.onmessage({data: JSON.stringify({size: 1})});
    return channel.onmessage({data: new Uint8Array([number]).buffer});
  };
  const rendering = frame(1);
  frame(2); frame(3);
  await new Promise(setImmediate);
  assert.equal(decodes.length, 1);
  decodes.shift()();
  await new Promise(setImmediate);
  assert.deepEqual(painted, [1]);
  decodes.shift()();
  await rendering;
  assert.deepEqual(painted, [1, 3]);
  const pending = frame(4);
  await new Promise(setImmediate);
  element("disconnect").onclick();
  decodes.shift()();
  await pending;
  assert.deepEqual(painted, [1, 3]);
  assert.deepEqual(closed, [1, 3, 4]);
});

test("pagehide cancels a pending offer even when the offer arrives last", async () => {
  const elements = new Map(), events = {}, cancellations = [];
  const element = id => {
    if (!elements.has(id)) elements.set(id, {addEventListener() {}});
    return elements.get(id);
  };
  let notifyOffer, completeOffer;
  const posted = new Promise(resolve => { notifyOffer = resolve; });
  class Peer {
    createDataChannel() { return {}; }
    async createOffer() { return {type: "offer", sdp: "v=0"}; }
    async setLocalDescription(offer) { this.localDescription = offer; this.iceGatheringState = "complete"; }
    close() {}
  }
  vm.runInNewContext(readFileSync(join(__dirname, "web.js"), "utf8"), {
    window: {isSecureContext: true, RTCPeerConnection: Peer, crypto: webcrypto,
      addEventListener(name, callback) { events[name] = callback; }},
    document: {getElementById: element}, history: {replaceState() {}},
    location: {hash: "#" + "0".repeat(64) + "." + "1".repeat(64), pathname: "/", hostname: "localhost"},
    crypto: webcrypto, RTCPeerConnection: Peer, TextEncoder, AbortSignal,
    fetch: async (_, options) => {
      const body = JSON.parse(options.body);
      if (body.action === "cancel") {
        assert.equal(options.keepalive, true);
        cancellations.push(body.id);
        return {};
      }
      assert.equal(body.action, "offer");
      notifyOffer(body.id);
      return new Promise(resolve => { completeOffer = resolve; });
    },
  });
  const connecting = element("connect").onclick();
  const id = await posted;
  events.pagehide();
  assert.deepEqual(cancellations, [id]);
  completeOffer({ok: true, json: async () => ({action: "waiting", id})});
  await connecting;
  assert.deepEqual(cancellations, [id, id]);
});

test("congestion preserves unsent text and releases previously held input", async () => {
  const elements = new Map(), sent = [];
  let screenFocus = 0;
  function element(id) {
    if (!elements.has(id)) elements.set(id, {
      addEventListener(name, listener) { this[name] = listener; },
      focus() { if (id === "screen") screenFocus++; },
    });
    return elements.get(id);
  }
  const channel = {
    readyState: "connecting",
    bufferedAmount: 0,
    send(value) { sent.push(JSON.parse(value)); },
  };
  let ready;
  const connected = new Promise(resolve => { ready = resolve; });
  class Peer {
    createDataChannel() { return channel; }
    createOffer() { ready(); return new Promise(() => {}); }
  }
  vm.runInNewContext(readFileSync(join(__dirname, "web.js"), "utf8"), {
    window: {isSecureContext: true, RTCPeerConnection: Peer, crypto: webcrypto, addEventListener() {}},
    document: {getElementById: element}, history: {replaceState() {}},
    location: {hash: "#" + "0".repeat(64) + "." + "1".repeat(64), pathname: "/", hostname: "localhost"},
    crypto: webcrypto, RTCPeerConnection: Peer, TextEncoder,
  });
  element("connect").onclick();
  await connected;
  const input = element("text");
  const submit = () => element("textForm").onsubmit({preventDefault() {}});
  input.value = "keep this draft";
  submit();
  channel.readyState = "open";
  channel.bufferedAmount = 65536;
  submit();
  assert.equal(input.value, "keep this draft");
  assert.equal(screenFocus, 0);
  assert.deepEqual(sent, []);
  channel.bufferedAmount = 0;
  submit();
  assert.deepEqual(sent, [{type: "text", text: "keep this draft"}]);
  assert.equal(input.value, "");
  assert.equal(screenFocus, 1);
  const screen = element("screen");
  const key = {code:"ShiftLeft", preventDefault() {}};
  screen.keydown(key);
  channel.bufferedAmount = 65536;
  screen.keyup(key);
  screen.onblur();
  channel.bufferedAmount = 0;
  channel.onbufferedamountlow();
  channel.onbufferedamountlow();
  assert.deepEqual(sent.slice(1), [{type:"keydown", code:"ShiftLeft"}, {type:"release"}]);
});

test("joining and leaving a call handles denial and stops a late microphone track", async () => {
  const elements = new Map(), replacements = [];
  function element(id) {
    if (!elements.has(id)) elements.set(id, {
      addEventListener() {}, setAttribute() {}, toggleAttribute() {}, pause() {},
    });
    return elements.get(id);
  }
  const track = {stops: 0, stop() { this.stops++; }};
  const stream = {getAudioTracks: () => [track]};
  let peer, plays = 0, pauses = 0;
  element("callAudio").play = async () => { plays++; };
  element("callAudio").pause = () => { pauses++; };
  let getUserMedia = async () => { throw new Error("Permission denied"); };
  let ready;
  const initialized = new Promise(resolve => { ready = resolve; });
  class Peer {
    constructor() { peer = this; }
    addTransceiver() { return {sender: {async replaceTrack(value) { replacements.push(value); }}}; }
    createDataChannel() { return {}; }
    createOffer() { ready(); return new Promise(() => {}); }
    close() {}
  }
  vm.runInNewContext(readFileSync(join(__dirname, "web.js"), "utf8"), {
    window: {isSecureContext: true, RTCPeerConnection: Peer, crypto: webcrypto, addEventListener() {}},
    document: {getElementById: element}, history: {replaceState() {}},
    location: {hash: "#" + "0".repeat(64) + "." + "1".repeat(64) + ".present", pathname: "/", hostname: "localhost"},
    MediaStream: class {},
    navigator: {mediaDevices: {getUserMedia: () => getUserMedia()}},
    crypto: webcrypto, RTCPeerConnection: Peer, TextEncoder,
  });
  element("connect").onclick();
  await initialized;
  peer.ontrack({track:{kind:"audio"}});
  assert.equal(plays, 1);
  const voice = element("voice");
  await voice.onclick();
  assert.equal(voice.disabled, false);
  assert.equal(voice.textContent, "加入通话");
  assert.match(element("voiceStatus").textContent, /无法使用麦克风/);
  getUserMedia = async () => stream;
  await voice.onclick();
  assert.equal(voice.textContent, "退出通话");
  assert.equal(replacements.at(-1), track);
  await voice.onclick();
  assert.equal(track.stops, 1);
  assert.equal(replacements.at(-1), null);
  assert.equal(voice.textContent, "加入通话");
  assert.equal(pauses, 0);
  let finishAcquisition;
  getUserMedia = () => new Promise(resolve => { finishAcquisition = resolve; });
  const joining = voice.onclick();
  assert.equal(voice.disabled, true);
  element("disconnect").onclick();
  finishAcquisition(stream);
  await joining;
  assert.equal(track.stops, 2);
  assert.equal(replacements.at(-1), null);
  assert.equal(voice.textContent, "加入通话");
});

test("datachannel error frames do not drop in-flight JPEG chunks or disconnect, and suppressed confirm allows second-click disconnect", async () => {
  const elements = new Map(), sent = [];
  function element(id) {
    if (!elements.has(id)) elements.set(id, {
      hidden: id === "session",
      textContent: "",
      addEventListener(name, listener) { this[name] = listener; },
      focus() {},
      requestFullscreen() { document.fullscreenElement = this; return Promise.resolve(); },
      getContext: () => ({drawImage: image => painted.push(image.number)}),
    });
    return elements.get(id);
  }
  const painted = [], closed = [];
  const channel = {
    readyState: "open",
    bufferedAmount: 0,
    send(v) { sent.push(JSON.parse(v)); },
    close() {},
  };
  let ready;
  const connected = new Promise(resolve => { ready = resolve; });
  class Peer {
    createDataChannel() { return channel; }
    createOffer() { ready(); return new Promise(() => {}); }
    close() {}
  }
  const document = {
    fullscreenElement: null,
    getElementById: element,
    exitFullscreen() { this.fullscreenElement = null; return Promise.resolve(); },
    addEventListener() {},
  };
  // Simulate sandboxed WebView where window.confirm is suppressed (always returns false).
  const window = {
    isSecureContext: true,
    RTCPeerConnection: Peer,
    crypto: webcrypto,
    confirm: () => false,
    addEventListener() {},
  };
  vm.runInNewContext(readFileSync(join(__dirname, "web.js"), "utf8"), {
    window, document, history: {replaceState() {}},
    location: {hash: "#" + "0".repeat(64) + "." + "1".repeat(64), pathname: "/", hostname: "localhost"},
    crypto: webcrypto, RTCPeerConnection: Peer, Blob, TextEncoder, Date, setTimeout, clearTimeout,
    createImageBitmap: async blob => {
      const arr = new Uint8Array(await blob.arrayBuffer());
      return {number: arr[0] * 10 + arr[1], width: 2, height: 2, close: () => closed.push(arr.length)};
    },
  });

  element("connect").onclick();
  await connected;

  // Start a 2-chunk JPEG frame, inject 6 DataChannel message_too_large error frames mid-flight, then finish chunk 2.
  await channel.onmessage({data: JSON.stringify({size: 2})});
  await channel.onmessage({data: new Uint8Array([4]).buffer});
  for (let i = 0; i < 6; i++) {
    await channel.onmessage({data: JSON.stringify({kind: "error", value: "message_too_large"})});
  }
  await channel.onmessage({data: new Uint8Array([2]).buffer});

  assert.equal(element("session").hidden, false, "session must stay connected after >5 error control frames");
  assert.deepEqual(painted, [42], "in-flight multi-chunk JPEG frame must not be dropped by error control frames");
  assert.match(element("voiceStatus").textContent, /过长/);

  // Bare F11 must not be intercepted by e.preventDefault(), while NumpadEnter is forwarded.
  let f11Prevented = false, numpadPrevented = false;
  element("screen").keydown({code: "F11", preventDefault() { f11Prevented = true; }});
  element("screen").keydown({code: "NumpadEnter", preventDefault() { numpadPrevented = true; }});
  assert.equal(f11Prevented, false);
  assert.equal(numpadPrevented, true);
  assert.deepEqual(sent.at(-1), {type: "keydown", code: "NumpadEnter"});

  // Fullscreen button toggles fullscreenElement.
  element("fullscreen").onclick();
  assert.equal(document.fullscreenElement, element("session"));
  element("fullscreen").onclick();
  assert.equal(document.fullscreenElement, null);

  // Suppressed window.confirm() returning false arms inline second-click disconnect instead of trapping user.
  element("disconnect").onclick();
  assert.equal(element("session").hidden, false);
  assert.equal(element("disconnect").textContent, "再次点击断开");
  element("disconnect").onclick();
  assert.equal(element("session").hidden, true);
  assert.equal(element("disconnect").textContent, "断开");
});
