import React, { useRef, useState } from "react";
import integrity from "./release-integrity.json";

export function MirrorLink({ file, children, ...props }) {
  const [message, setMessage] = useState("");
  const active = useRef(false);
  const origin = file.url;
  const checksum = integrity[origin];
  const mirror = "https://gh-proxy.org/" + origin;
  const cdnOnly = window.location.hostname === "piulink.atipiu.org";

  async function download(event) {
    if (!checksum || event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    if (active.current) return;
    active.current = true;
    setMessage("正在通过 CDN 下载并校验…");
    const controller = new AbortController();
    let idleTimer;
    const resetIdleTimer = () => {
      clearTimeout(idleTimer);
      idleTimer = setTimeout(() => controller.abort(), 90000);
    };
    try {
      resetIdleTimer();
      const response = await fetch(mirror, {
        credentials: "omit", referrerPolicy: "no-referrer", signal: controller.signal,
      });
      if (!response.ok || !response.body) throw new Error("mirror unavailable");
      const reader = response.body.getReader();
      const bytes = new Uint8Array(file.bytes);
      let received = 0;
      let lastPercent = -1;
      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        if (!value.length) continue;
        resetIdleTimer();
        if (received + value.length > bytes.length) throw new Error("unexpected download size");
        bytes.set(value, received);
        received += value.length;
        const percent = Math.floor(received * 100 / bytes.length);
        if (percent !== lastPercent) {
          setMessage(`正在通过 CDN 下载 ${percent}%`);
          lastPercent = percent;
        }
      }
      clearTimeout(idleTimer);
      if (received !== bytes.length) throw new Error("incomplete download");
      setMessage("正在校验文件…");
      const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
      if ("sha256-" + btoa(String.fromCharCode(...digest)) !== checksum) throw new Error("checksum mismatch");
      const blob = new Blob([bytes], { type: "application/octet-stream" });
      const url = URL.createObjectURL(blob);
      const link = document.createElement("a");
      link.href = url;
      link.download = decodeURIComponent(origin.slice(origin.lastIndexOf("/") + 1));
      document.body.append(link);
      link.click();
      link.remove();
      setTimeout(() => URL.revokeObjectURL(url), 60000);
      setMessage("文件已校验，已交给浏览器下载。");
    } catch {
      controller.abort();
      if (cdnOnly) {
        setMessage("CDN 下载未完成或校验失败，请重新点击下载。");
      } else {
        setMessage("镜像未能完成校验，正在从 GitHub 下载。");
        window.location.assign(origin);
      }
    } finally {
      clearTimeout(idleTimer);
      active.current = false;
    }
  }

  return (
    <span className="download-route">
      <a {...props} href={checksum || cdnOnly ? mirror : origin} onClick={download} referrerPolicy="no-referrer">{children}</a>
      {checksum && !cdnOnly && <a className="download-origin" href={origin} aria-label={file.format + " GitHub 原始下载"}>GitHub 原始下载</a>}
      <small role="status" className="download-status">{message}</small>
    </span>
  );
}
