import React, { useRef, useState } from "react";
import integrity from "./release-integrity.json";

export function MirrorLink({ file, children, ...props }) {
  const [message, setMessage] = useState("");
  const active = useRef(false);
  const origin = file.url;
  const checksum = integrity[origin];
  const mirror = "https://gh-proxy.org/" + origin;

  async function download(event) {
    if (!checksum || event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    if (active.current) return;
    active.current = true;
    setMessage("正在通过 CDN 下载并校验…");
    try {
      const response = await fetch(mirror, {
        integrity: checksum, credentials: "omit", referrerPolicy: "no-referrer",
        signal: AbortSignal.timeout(180000),
      });
      if (!response.ok) throw new Error("mirror unavailable");
      const blob = await response.blob();
      if (blob.size !== file.bytes) throw new Error("unexpected download size");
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
      setMessage("镜像未能完成校验，正在从 GitHub 下载。");
      window.location.assign(origin);
    } finally {
      active.current = false;
    }
  }

  return (
    <span className="download-route">
      <a {...props} href={checksum ? mirror : origin} onClick={download} referrerPolicy="no-referrer">{children}</a>
      {checksum && <a className="download-origin" href={origin} aria-label={file.format + " GitHub 原始下载"}>GitHub 原始下载</a>}
      <small role="status" className="download-status">{message}</small>
    </span>
  );
}
