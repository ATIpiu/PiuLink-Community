from __future__ import annotations

import asyncio
import logging
import os
import shutil
import tempfile
from pathlib import Path
from typing import Any

import httpx

logger = logging.getLogger("piulink.media")


class MediaProcessor:
    """Downloads QQ image/video attachments and extracts keyframes from videos using ffmpeg."""

    def __init__(
        self,
        *,
        ffmpeg_bin: str = "ffmpeg",
        ffprobe_bin: str = "ffprobe",
        max_download_bytes: int = 50 * 1024 * 1024,
        max_frames: int = 4,
        download_timeout: float = 25.0,
    ) -> None:
        self.ffmpeg_bin = ffmpeg_bin
        self.ffprobe_bin = ffprobe_bin
        self.max_download_bytes = max_download_bytes
        self.max_frames = max_frames
        self.download_timeout = download_timeout

    async def prepare_attachment_frames(
        self, attachments: list[Any]
    ) -> tuple[str | None, list[str]]:
        """
        Downloads supported image/video attachments into a temp dir and extracts video frames.
        Returns (temp_dir, list_of_image_paths). Caller is responsible for cleaning up temp_dir.
        """
        if not attachments:
            return None, []

        temp_dir = tempfile.mkdtemp(prefix="piulink-media-")
        image_paths: list[str] = []

        try:
            async with httpx.AsyncClient(
                timeout=self.download_timeout, follow_redirects=True
            ) as client:
                for idx, att in enumerate(attachments[:3]):
                    url = getattr(att, "url", None) or (
                        att.get("url") if isinstance(att, dict) else None
                    )
                    ctype = str(
                        getattr(att, "content_type", None)
                        or (att.get("content_type") if isinstance(att, dict) else "")
                        or ""
                    ).lower()
                    filename = str(
                        getattr(att, "filename", None)
                        or (att.get("filename") if isinstance(att, dict) else "")
                        or ""
                    ).lower()

                    if not url:
                        continue
                    if url.startswith("//"):
                        url = "https:" + url

                    is_video = ctype.startswith("video/") or filename.endswith(
                        (".mp4", ".mov", ".mkv", ".webm", ".avi")
                    )
                    is_image = ctype.startswith("image/") or filename.endswith(
                        (".png", ".jpg", ".jpeg", ".webp", ".bmp")
                    )
                    if not (is_video or is_image):
                        continue

                    ext = ".mp4" if is_video else ".jpg"
                    local_file = os.path.join(temp_dir, f"att_{idx}{ext}")
                    ok = await self._download_file(client, url, local_file)
                    if not ok:
                        continue

                    if is_image:
                        image_paths.append(local_file)
                    elif is_video:
                        frames = await self._extract_video_frames(local_file, temp_dir, idx)
                        image_paths.extend(frames)
        except Exception as exc:
            logger.warning("Failed to prepare attachment frames: %s", exc)

        if not image_paths:
            shutil.rmtree(temp_dir, ignore_errors=True)
            return None, []
        return temp_dir, image_paths

    async def _download_file(self, client: httpx.AsyncClient, url: str, dest: str) -> bool:
        try:
            async with client.stream("GET", url) as resp:
                resp.raise_for_status()
                total = 0
                with open(dest, "wb") as f:
                    async for chunk in resp.aiter_bytes(65536):
                        total += len(chunk)
                        if total > self.max_download_bytes:
                            logger.warning(
                                "Attachment exceeds %d bytes, skipping.",
                                self.max_download_bytes,
                            )
                            return False
                        f.write(chunk)
            return os.path.getsize(dest) > 0
        except Exception as exc:
            logger.warning("Attachment download failed (%s): %s", url[:80], exc)
            return False

    async def _probe_duration(self, video_path: str) -> float:
        try:
            proc = await asyncio.create_subprocess_exec(
                self.ffprobe_bin,
                "-v",
                "error",
                "-show_entries",
                "format=duration",
                "-of",
                "default=noprint_wrappers=1:nokey=1",
                video_path,
                stdout=asyncio.subprocess.PIPE,
                stderr=asyncio.subprocess.PIPE,
            )
            out, _ = await asyncio.wait_for(proc.communicate(), timeout=8.0)
            val = float(out.decode("utf-8", errors="ignore").strip() or "0")
            return max(0.0, val)
        except Exception:
            return 0.0

    async def _extract_video_frames(
        self, video_path: str, out_dir: str, att_idx: int
    ) -> list[str]:
        duration = await self._probe_duration(video_path)
        frame_pattern = os.path.join(out_dir, f"frame_{att_idx}_%02d.jpg")

        if duration > 0.5:
            fps = min(2.0, max(0.2, self.max_frames / duration))
            vf = f"fps={fps:.4f},scale='min(1280,iw)':-2"
        else:
            vf = "scale='min(1280,iw)':-2"

        proc = await asyncio.create_subprocess_exec(
            self.ffmpeg_bin,
            "-y",
            "-i",
            video_path,
            "-vf",
            vf,
            "-frames:v",
            str(self.max_frames),
            "-q:v",
            "3",
            frame_pattern,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.PIPE,
        )
        try:
            await asyncio.wait_for(proc.communicate(), timeout=20.0)
        except asyncio.TimeoutError:
            proc.kill()
            await proc.wait()
            logger.warning("ffmpeg frame extraction timed out for %s", video_path)
            return []

        frames = sorted(
            str(p)
            for p in Path(out_dir).glob(f"frame_{att_idx}_*.jpg")
            if p.stat().st_size > 0
        )
        return frames[: self.max_frames]

    @staticmethod
    def cleanup(temp_dir: str | None) -> None:
        if temp_dir:
            shutil.rmtree(temp_dir, ignore_errors=True)
