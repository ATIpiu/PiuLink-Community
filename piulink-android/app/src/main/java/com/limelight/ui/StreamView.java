package com.limelight.ui;

import android.annotation.TargetApi;
import android.content.Context;
import android.text.Editable;
import android.text.InputType;
import android.text.Selection;
import android.text.SpannableStringBuilder;
import android.util.AttributeSet;
import android.view.KeyEvent;
import android.view.SurfaceView;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.ExtractedText;
import android.view.inputmethod.ExtractedTextRequest;
import android.view.inputmethod.InputConnection;

public class StreamView extends SurfaceView {
    private static final int MAX_BUFFERED_CHARS = 512;
    private static final int RETAINED_BUFFERED_CHARS = 256;

    private double desiredAspectRatio;
    private InputCallbacks inputCallbacks;
    private boolean textInputEnabled;
    private long inputGeneration;

    public void invalidateInputSession() { inputGeneration++; }

    public void setDesiredAspectRatio(double aspectRatio) {
        this.desiredAspectRatio = aspectRatio;
    }

    public void setInputCallbacks(InputCallbacks callbacks) {
        invalidateInputSession();
        this.inputCallbacks = callbacks;
    }

    public void setTextInputEnabled(boolean enabled) {
        if (textInputEnabled != enabled) invalidateInputSession();
        textInputEnabled = enabled;
    }

    public StreamView(Context context) {
        super(context);
    }

    public StreamView(Context context, AttributeSet attrs) {
        super(context, attrs);
    }

    public StreamView(Context context, AttributeSet attrs, int defStyleAttr) {
        super(context, attrs, defStyleAttr);
    }

    public StreamView(Context context, AttributeSet attrs, int defStyleAttr, int defStyleRes) {
        super(context, attrs, defStyleAttr, defStyleRes);
    }

    @Override
    protected void onMeasure(int widthMeasureSpec, int heightMeasureSpec) {
        // If no fixed aspect ratio has been provided, simply use the default onMeasure() behavior
        if (desiredAspectRatio == 0) {
            super.onMeasure(widthMeasureSpec, heightMeasureSpec);
            return;
        }

        // Based on code from: https://www.buzzingandroid.com/2012/11/easy-measuring-of-custom-views-with-specific-aspect-ratio/
        int widthSize = MeasureSpec.getSize(widthMeasureSpec);
        int heightSize = MeasureSpec.getSize(heightMeasureSpec);

        int measuredHeight, measuredWidth;
        if (widthSize > heightSize * desiredAspectRatio) {
            measuredHeight = heightSize;
            measuredWidth = (int)(measuredHeight * desiredAspectRatio);
        } else {
            measuredWidth = widthSize;
            measuredHeight = (int)(measuredWidth / desiredAspectRatio);
        }

        setMeasuredDimension(measuredWidth, measuredHeight);
    }

    @Override
    public boolean onKeyPreIme(int keyCode, KeyEvent event) {
        // This callbacks allows us to override dumb IME behavior like when
        // Samsung's default keyboard consumes Shift+Space.
        if (inputCallbacks != null) {
            if (event.getAction() == KeyEvent.ACTION_DOWN) {
                if (inputCallbacks.handleKeyDown(event)) {
                    return true;
                }
            }
            else if (event.getAction() == KeyEvent.ACTION_UP) {
                if (inputCallbacks.handleKeyUp(event)) {
                    return true;
                }
            }
        }

        return super.onKeyPreIme(keyCode, event);
    }

    @Override
    public boolean onCheckIsTextEditor() {
        return textInputEnabled;
    }

    @Override
    public InputConnection onCreateInputConnection(EditorInfo outAttrs) {
        if (!textInputEnabled) {
            return null;
        }
        outAttrs.inputType = InputType.TYPE_CLASS_TEXT |
                InputType.TYPE_TEXT_FLAG_MULTI_LINE |
                InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;
        outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI |
                EditorInfo.IME_FLAG_NO_FULLSCREEN;

        outAttrs.initialSelStart = 0;
        outAttrs.initialSelEnd = 0;
        final long generation = ++inputGeneration;
        final Editable editable = new SpannableStringBuilder();
        Selection.setSelection(editable, 0);
        return new BaseInputConnection(this, true) {
            private boolean current() { return textInputEnabled && generation == inputGeneration; }

            @Override
            public Editable getEditable() {
                return editable;
            }

            private void trimEditableIfNeeded() {
                int trim = computeTrimLength(editable, MAX_BUFFERED_CHARS, RETAINED_BUFFERED_CHARS,
                        getComposingSpanStart(editable));
                if (trim <= 0) return;
                int selStart = Math.max(0, Selection.getSelectionStart(editable));
                int selEnd = Math.max(0, Selection.getSelectionEnd(editable));
                editable.delete(0, trim);
                Selection.setSelection(editable, Math.max(0, selStart - trim), Math.max(0, selEnd - trim));
            }

            private void sendKeyCount(int keyCode, int count) {
                if (inputCallbacks == null || count <= 0) return;
                long now = android.os.SystemClock.uptimeMillis();
                for (int i = 0; i < count; i++) {
                    KeyEvent down = new KeyEvent(now, now, KeyEvent.ACTION_DOWN,
                            keyCode, 0);
                    KeyEvent up = new KeyEvent(now, now, KeyEvent.ACTION_UP,
                            keyCode, 0);
                    inputCallbacks.handleKeyDown(down);
                    inputCallbacks.handleKeyUp(up);
                }
            }

            @Override
            public ExtractedText getExtractedText(ExtractedTextRequest request, int flags) {
                if (!current()) return null;
                ExtractedText extracted = new ExtractedText();
                extracted.text = editable.toString();
                extracted.startOffset = 0;
                extracted.partialStartOffset = -1;
                extracted.partialEndOffset = -1;
                extracted.selectionStart = Math.max(0, Selection.getSelectionStart(editable));
                extracted.selectionEnd = Math.max(0, Selection.getSelectionEnd(editable));
                return extracted;
            }

            @Override public void closeConnection() {
                if (generation == inputGeneration) invalidateInputSession();
                super.closeConnection();
            }

            @Override
            public boolean commitText(CharSequence text, int newCursorPosition) {
                if (!current()) return false;
                boolean committed = super.commitText(text, newCursorPosition);
                if (inputCallbacks != null && text != null && text.length() > 0) {
                    inputCallbacks.handleTextInput(text);
                }
                trimEditableIfNeeded();
                return committed;
            }

            @Override
            public boolean finishComposingText() {
                if (!current()) return false;
                int compStart = getComposingSpanStart(editable);
                int compEnd = getComposingSpanEnd(editable);
                CharSequence pending = (compStart >= 0 && compEnd > compStart && compEnd <= editable.length())
                        ? editable.subSequence(compStart, compEnd).toString()
                        : null;
                boolean finished = super.finishComposingText();
                if (pending != null && pending.length() > 0 && inputCallbacks != null) {
                    inputCallbacks.handleTextInput(pending);
                }
                trimEditableIfNeeded();
                return finished;
            }

            private boolean handleSurroundingDelete(int beforeLength, int afterLength, boolean inCodePoints) {
                int selStart = Selection.getSelectionStart(editable);
                int selEnd = Selection.getSelectionEnd(editable);
                int compStart = getComposingSpanStart(editable);
                int compEnd = getComposingSpanEnd(editable);
                int remoteBackspaces = computeRemoteBackspaces(
                        editable, selStart, selEnd, compStart, compEnd, beforeLength, inCodePoints);
                int remoteForwardDeletes = computeRemoteForwardDeletes(
                        editable, selStart, selEnd, compStart, compEnd, afterLength, inCodePoints);
                boolean deleted = inCodePoints
                        ? super.deleteSurroundingTextInCodePoints(beforeLength, afterLength)
                        : super.deleteSurroundingText(beforeLength, afterLength);
                if (remoteBackspaces > 0) {
                    sendKeyCount(KeyEvent.KEYCODE_DEL, remoteBackspaces);
                }
                if (remoteForwardDeletes > 0) {
                    sendKeyCount(KeyEvent.KEYCODE_FORWARD_DEL, remoteForwardDeletes);
                }
                return deleted || remoteBackspaces > 0 || remoteForwardDeletes > 0;
            }

            @Override
            public boolean deleteSurroundingText(int beforeLength, int afterLength) {
                if (!current()) return false;
                return handleSurroundingDelete(beforeLength, afterLength, false);
            }

            @Override
            public boolean deleteSurroundingTextInCodePoints(int beforeLength, int afterLength) {
                if (!current()) return false;
                return handleSurroundingDelete(beforeLength, afterLength, true);
            }
        };
    }

    /**
     * Computes how many UTF-16 chars to trim from the front of the local IME buffer without
     * cutting into the active composing span or splitting a UTF-16 surrogate pair.
     */
    static int computeTrimLength(CharSequence text, int maxBufferedChars, int retainedBufferedChars, int compStart) {
        if (text == null || text.length() <= maxBufferedChars) return 0;
        int trim = text.length() - retainedBufferedChars;
        if (compStart >= 0) {
            trim = Math.min(trim, compStart);
        }
        if (trim <= 0) return 0;
        if (trim < text.length()
                && Character.isLowSurrogate(text.charAt(trim))
                && Character.isHighSurrogate(text.charAt(trim - 1))) {
            trim--;
        }
        return Math.max(0, trim);
    }

    /**
     * Matches AOSP BaseInputConnection's deletion anchor: selection is expanded around the
     * composing span, so deletions always happen outside the composing span in committed text.
     * Converts deleted UTF-16 units to Unicode code points so surrogate pairs (e.g. emoji) send
     * a single remote Backspace rather than two.
     */
    static int computeRemoteBackspaces(CharSequence text, int selStart, int selEnd,
                                       int compStart, int compEnd, int beforeLength,
                                       boolean inCodePoints) {
        if (beforeLength <= 0) return 0;
        if (inCodePoints) return beforeLength;
        int len = text == null ? 0 : text.length();
        int a = Math.max(0, Math.min(len, selStart));
        int b = Math.max(0, Math.min(len, selEnd));
        if (a > b) a = b;
        if (compStart >= 0 && compEnd >= 0) {
            int ca = Math.max(0, Math.min(len, Math.min(compStart, compEnd)));
            if (ca < a) a = ca;
        }
        int localChars = Math.min(beforeLength, a);
        int localCodePoints = localChars > 0 ? Character.codePointCount(text, a - localChars, a) : 0;
        int beyondBuffer = beforeLength - localChars;
        return localCodePoints + beyondBuffer;
    }

    static int computeRemoteForwardDeletes(CharSequence text, int selStart, int selEnd,
                                           int compStart, int compEnd, int afterLength,
                                           boolean inCodePoints) {
        if (afterLength <= 0) return 0;
        if (inCodePoints) return afterLength;
        int len = text == null ? 0 : text.length();
        int a = Math.max(0, Math.min(len, selStart));
        int b = Math.max(0, Math.min(len, selEnd));
        if (b < a) b = a;
        if (compStart >= 0 && compEnd >= 0) {
            int cb = Math.max(0, Math.min(len, Math.max(compStart, compEnd)));
            if (cb > b) b = cb;
        }
        int localChars = Math.min(afterLength, len - b);
        int localCodePoints = localChars > 0 ? Character.codePointCount(text, b, b + localChars) : 0;
        int beyondBuffer = afterLength - localChars;
        return localCodePoints + beyondBuffer;
    }

    public interface InputCallbacks {
        boolean handleKeyUp(KeyEvent event);
        boolean handleKeyDown(KeyEvent event);
        void handleTextInput(CharSequence text);
    }
}
