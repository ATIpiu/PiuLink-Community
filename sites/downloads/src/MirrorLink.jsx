import React, { useRef, useState } from "react";

const official = "https://piulink.atipiu.org:8443/updates/releases/";

export function MirrorLink({ file, children, ...props }) {
  const [message, setMessage] = useState("");
  const active = useRef(false);
  const origin = file.url;
  const mirror = official + origin.split("/").slice(-2).join("/");

  async function download(event) {
    if (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    if (active.current) return;
    active.current = true;
    const controller = new AbortController();
    const timeout = setTimeout(() => controller.abort(), 6000);
    try {
      const response = await fetch(mirror, {
        method: "HEAD", credentials: "omit", referrerPolicy: "no-referrer", signal: controller.signal,
      });
      if (!response.ok || Number(response.headers.get("Content-Length")) !== file.bytes) {
        throw new Error("official download unavailable");
      }
      setMessage("正在从官网下载。");
      window.location.assign(mirror);
    } catch {
      setMessage("官网暂不可用，正在尝试 GitHub 备用下载。");
      window.location.assign(origin);
    } finally {
      clearTimeout(timeout);
      active.current = false;
    }
  }

  return (
    <span className="download-route">
      <a {...props} href={mirror} onClick={download} referrerPolicy="no-referrer">{children}</a>
      <a className="download-origin" href={origin} aria-label={file.format + " GitHub 备用下载"}>GitHub 备用</a>
      <small role="status" className="download-status">{message}</small>
    </span>
  );
}
