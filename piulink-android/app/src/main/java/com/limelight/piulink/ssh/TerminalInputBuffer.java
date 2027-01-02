package com.limelight.piulink.ssh;

import java.util.ArrayDeque;
import java.util.Arrays;

/** One paste is admitted in full or rejected, never partially queued as a command. */
final class TerminalInputBuffer {
    static final int FRAME_BYTES = 16384;
    private static final int MAX_FRAMES = 16;
    private final ArrayDeque<byte[]> frames = new ArrayDeque<>();

    synchronized boolean offer(byte[] bytes, int offset, int length) {
        if (offset < 0 || length < 0 || offset > bytes.length - length)
            throw new IndexOutOfBoundsException();
        if (length > MAX_FRAMES * FRAME_BYTES) return false;
        int needed = (length + FRAME_BYTES - 1) / FRAME_BYTES;
        if (needed > MAX_FRAMES - frames.size()) return false;
        for (int start = offset; start < offset + length; start += FRAME_BYTES)
            frames.addLast(Arrays.copyOfRange(bytes, start, Math.min(start + FRAME_BYTES, offset + length)));
        return true;
    }
    synchronized byte[] poll() { return frames.pollFirst(); }
    synchronized boolean isEmpty() { return frames.isEmpty(); }
    synchronized void clear() { frames.clear(); }

    /**
     * Converts stateful Android IME composing updates (e.g. Gboard predictive/Pinyin spans)
     * into exact 1:1 incremental terminal byte sequences (DEL backspaces + changed suffix)
     * so WebView/xterm.js never sees or re-emits composing spans.
     */
    static final class ComposingTracker {
        private String activeComposing = "";

        private static String computeDelta(String previous, String next) {
            int common = 0;
            int limit = Math.min(previous.length(), next.length());
            while (common < limit && previous.charAt(common) == next.charAt(common)) {
                common++;
            }
            int backspaces = previous.length() - common;
            if (backspaces == 0 && common == next.length()) {
                return "";
            }
            StringBuilder out = new StringBuilder(backspaces + (next.length() - common));
            for (int i = 0; i < backspaces; i++) {
                out.append('\u007f');
            }
            out.append(next, common, next.length());
            return out.toString();
        }

        synchronized String onComposingText(CharSequence text) {
            String next = text == null ? "" : text.toString();
            String delta = computeDelta(activeComposing, next);
            activeComposing = next;
            return delta;
        }

        synchronized String onCommitText(CharSequence text) {
            String committed = text == null ? "" : text.toString();
            String delta = computeDelta(activeComposing, committed);
            activeComposing = "";
            return delta;
        }

        synchronized void onFinishComposing() {
            activeComposing = "";
        }

        synchronized String onDeleteSurrounding(int beforeLength, int afterLength) {
            if (beforeLength <= 0) {
                return "";
            }
            if (!activeComposing.isEmpty()) {
                int remove = Math.min(beforeLength, activeComposing.length());
                activeComposing = activeComposing.substring(0, activeComposing.length() - remove);
            }
            StringBuilder out = new StringBuilder(beforeLength);
            for (int i = 0; i < beforeLength; i++) {
                out.append('\u007f');
            }
            return out.toString();
        }

        synchronized boolean hasActiveComposing() {
            return !activeComposing.isEmpty();
        }

        synchronized void reset() {
            activeComposing = "";
        }
    }
}
