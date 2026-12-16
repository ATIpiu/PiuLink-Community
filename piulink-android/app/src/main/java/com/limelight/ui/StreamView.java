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
                if (editable.length() <= MAX_BUFFERED_CHARS) return;
                int trim = editable.length() - RETAINED_BUFFERED_CHARS;
                int compStart = getComposingSpanStart(editable);
                if (compStart >= 0) {
                    trim = Math.min(trim, compStart);
                }
                if (trim <= 0) return;
                int selStart = Math.max(0, Selection.getSelectionStart(editable));
                int selEnd = Math.max(0, Selection.getSelectionEnd(editable));
                editable.delete(0, trim);
                Selection.setSelection(editable, Math.max(0, selStart - trim), Math.max(0, selEnd - trim));
            }

            private void sendBackspaceCount(int count) {
                if (inputCallbacks == null || count <= 0) return;
                long now = android.os.SystemClock.uptimeMillis();
                for (int i = 0; i < count; i++) {
                    KeyEvent down = new KeyEvent(now, now, KeyEvent.ACTION_DOWN,
                            KeyEvent.KEYCODE_DEL, 0);
                    KeyEvent up = new KeyEvent(now, now, KeyEvent.ACTION_UP,
                            KeyEvent.KEYCODE_DEL, 0);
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

            @Override
            public boolean deleteSurroundingText(int beforeLength, int afterLength) {
                if (!current()) return false;
                // Gboard, Samsung Keyboard, and several Chinese IMEs express Backspace as
                // deleteSurroundingText(). Composing characters live only in the local
                // editable buffer, so only forward deletions of committed/remote text.
                int remoteDeletes = 0;
                if (beforeLength > 0) {
                    int selStart = Math.max(0, Selection.getSelectionStart(editable));
                    int compStart = getComposingSpanStart(editable);
                    int compEnd = getComposingSpanEnd(editable);
                    int composingBefore = 0;
                    if (compStart >= 0 && compEnd > compStart && selStart > compStart && selStart <= compEnd) {
                        composingBefore = Math.min(beforeLength, selStart - compStart);
                    }
                    remoteDeletes = beforeLength - composingBefore;
                }
                boolean deleted = super.deleteSurroundingText(beforeLength, afterLength);
                if (remoteDeletes > 0) {
                    sendBackspaceCount(remoteDeletes);
                    return true;
                }
                return deleted;
            }
        };
    }

    public interface InputCallbacks {
        boolean handleKeyUp(KeyEvent event);
        boolean handleKeyDown(KeyEvent event);
        void handleTextInput(CharSequence text);
    }
}
