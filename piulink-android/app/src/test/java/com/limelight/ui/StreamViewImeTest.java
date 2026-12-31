package com.limelight.ui;

import android.view.KeyEvent;
import org.junit.Test;

import static org.junit.Assert.assertEquals;

public class StreamViewImeTest {
    @Test
    public void composingDeleteForwardsCommittedPrefixBackspace() {
        // Committed "ab" + composing "ni" (indices 2..4), cursor at end (4).
        // AOSP BaseInputConnection expands selection over composing span and deletes 'b' before index 2.
        int backspaces = StreamView.computeRemoteBackspaces("abni", 4, 4, 2, 4, 1, false);
        assertEquals(1, backspaces);
    }

    @Test
    public void surrogatePairDeleteSendsSingleBackspace() {
        // "a" + U+1F600 (2 UTF-16 code units), total length 3.
        String text = "a\uD83D\uDE00";
        assertEquals(1, StreamView.computeRemoteBackspaces(text, 3, 3, -1, -1, 2, false));
        // Deleting all 3 UTF-16 units ("a" + emoji) = 2 Unicode code points.
        assertEquals(2, StreamView.computeRemoteBackspaces(text, 3, 3, -1, -1, 3, false));
    }

    @Test
    public void emptyLocalBufferStillForwardsBackspaceForPreExistingRemoteText() {
        assertEquals(1, StreamView.computeRemoteBackspaces("", 0, 0, -1, -1, 1, false));
        assertEquals(2, StreamView.computeRemoteBackspaces("", 0, 0, -1, -1, 2, true));
    }

    @Test
    public void codePointDeleteForwardsExactCodePointCount() {
        assertEquals(1, StreamView.computeRemoteBackspaces("abni", 4, 4, 2, 4, 1, true));
        assertEquals(2, StreamView.computeRemoteForwardDeletes("abnicd", 4, 4, 2, 4, 2, true));
    }

    @Test
    public void forwardDeleteCountsCodePointsAfterComposingSpan() {
        String text = "abni\uD83D\uDE00z";
        // Composing "ni" at [2, 4), cursor inside composing at 3; after-delete starts at 4.
        assertEquals(1, StreamView.computeRemoteForwardDeletes(text, 3, 3, 2, 4, 2, false));
        assertEquals(2, StreamView.computeRemoteForwardDeletes(text, 3, 3, 2, 4, 3, false));
    }

    @Test
    public void trimLengthAlignsToCodePointBoundary() {
        // 5 chars: "aaa" + emoji (high at 3, low at 4).
        // max=4, retained=1 -> raw trim = 5 - 1 = 4, which lands on low surrogate at index 4.
        String text = "aaa\uD83D\uDE00";
        assertEquals(3, StreamView.computeTrimLength(text, 4, 1, -1));

        // Composing starts at 2 -> trim capped at 2.
        assertEquals(2, StreamView.computeTrimLength(text, 4, 1, 2));
    }

    @Test
    public void replaceDiffCountsCommittedSuffixAndExcludesComposingSpan() {
        // Committed "今天天气", cursor at 4, IME replaces [2, 4) ("天气") with "真好".
        StreamView.ReplaceDiff diff = StreamView.computeReplaceDiff("今天天气", 4, 4, -1, -1, 2, 4);
        assertEquals(2, diff.backspaces);
        assertEquals(0, diff.forwardDeletes);

        // Committed "ab" + composing "ni" at [2, 4), cursor at 4; replace [1, 4) deletes only committed 'b'.
        StreamView.ReplaceDiff composingDiff = StreamView.computeReplaceDiff("abni", 4, 4, 2, 4, 1, 4);
        assertEquals(1, composingDiff.backspaces);
        assertEquals(0, composingDiff.forwardDeletes);

        // Pure insertion at cursor sends zero deletes.
        StreamView.ReplaceDiff insertDiff = StreamView.computeReplaceDiff("hello", 5, 5, -1, -1, 5, 5);
        assertEquals(0, insertDiff.backspaces);
        assertEquals(0, insertDiff.forwardDeletes);

        // Surrogate pair counts as a single backspace, and text after cursor counts as forward deletes.
        StreamView.ReplaceDiff mixedDiff = StreamView.computeReplaceDiff("a\uD83D\uDE00cd", 3, 3, -1, -1, 1, 5);
        assertEquals(1, mixedDiff.backspaces);
        assertEquals(2, mixedDiff.forwardDeletes);
    }

    @Test
    public void contextMenuActionsMapToRemoteCtrlShortcuts() {
        assertEquals(KeyEvent.KEYCODE_C, StreamView.contextMenuActionToKeyCode(android.R.id.copy));
        assertEquals(KeyEvent.KEYCODE_V, StreamView.contextMenuActionToKeyCode(android.R.id.paste));
        assertEquals(KeyEvent.KEYCODE_V, StreamView.contextMenuActionToKeyCode(android.R.id.pasteAsPlainText));
        assertEquals(KeyEvent.KEYCODE_X, StreamView.contextMenuActionToKeyCode(android.R.id.cut));
        assertEquals(KeyEvent.KEYCODE_A, StreamView.contextMenuActionToKeyCode(android.R.id.selectAll));
        assertEquals(KeyEvent.KEYCODE_Z, StreamView.contextMenuActionToKeyCode(android.R.id.undo));
        assertEquals(KeyEvent.KEYCODE_Y, StreamView.contextMenuActionToKeyCode(android.R.id.redo));
        assertEquals(KeyEvent.KEYCODE_UNKNOWN, StreamView.contextMenuActionToKeyCode(0));
    }
}
