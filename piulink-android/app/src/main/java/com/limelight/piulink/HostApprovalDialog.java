package com.limelight.piulink;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.StateListDrawable;
import android.os.Build;
import android.text.InputFilter;
import android.text.InputType;
import android.text.TextUtils;
import android.text.method.PasswordTransformationMethod;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.ScrollView;
import android.widget.TextView;

import androidx.core.content.ContextCompat;

import com.limelight.R;
import com.limelight.piulink.access.DeviceAccessFlow;
import com.limelight.utils.FluidMotion;
import com.limelight.utils.TouchDialog;

/**
 * Unified "Waiting for Host Confirmation + Password Input" glass/material card dialog
 * shared by AddComputerManually and MonitorSelection.
 */
public final class HostApprovalDialog {
    public interface Listener {
        void onSubmitPassword(String password);
        void onCancel();
    }

    private final Activity activity;
    private final AlertDialog dialog;
    private final TextView hostNameView;
    private final TextView fingerprintBadge;
    private final TextView waitingLabel;
    private final LinearLayout waitingPill;
    private final LinearLayout passwordSection;
    private final EditText passwordInput;
    private final TextView togglePasswordButton;
    private final TextView errorView;
    private final Button submitButton;
    private final Button cancelButton;
    private Listener listener;
    private boolean connectingMode;
    private boolean passwordVisible;
    private boolean passwordBusy;
    private boolean dismissedProgrammatically;

    private HostApprovalDialog(Activity activity, String hostName, String fingerprint,
                               boolean connecting, String statusMessage, Listener listener) {
        this.activity = activity;
        this.listener = listener;
        this.connectingMode = connecting;

        float density = activity.getResources().getDisplayMetrics().density;
        int padH = dp(density, 20);
        int padTop = dp(density, 18);
        int padBottom = dp(density, 20);

        LinearLayout root = new LinearLayout(activity);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(padH, padTop, padH, padBottom);

        // Header: Host name + short fingerprint badge
        hostNameView = new TextView(activity);
        hostNameView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 18f);
        hostNameView.setTypeface(Typeface.create("sans-serif-medium", Typeface.BOLD));
        hostNameView.setTextColor(ContextCompat.getColor(activity, R.color.piulink_text_primary));
        hostNameView.setMaxLines(2);
        hostNameView.setEllipsize(TextUtils.TruncateAt.END);
        root.addView(hostNameView, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        fingerprintBadge = new TextView(activity);
        fingerprintBadge.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        fingerprintBadge.setTypeface(Typeface.MONOSPACE);
        fingerprintBadge.setTextColor(ContextCompat.getColor(activity, R.color.piulink_text_secondary));
        fingerprintBadge.setPadding(dp(density, 10), dp(density, 4), dp(density, 10), dp(density, 4));
        GradientDrawable badgeBg = new GradientDrawable();
        badgeBg.setCornerRadius(dp(density, 999));
        badgeBg.setColor(ContextCompat.getColor(activity, R.color.airbuddy_neutral_badge_bg));
        badgeBg.setStroke(Math.max(1, dp(density, 1)),
                ContextCompat.getColor(activity, R.color.airbuddy_neutral_badge_rim));
        fingerprintBadge.setBackground(badgeBg);
        LinearLayout.LayoutParams badgeLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        badgeLp.topMargin = dp(density, 6);
        root.addView(fingerprintBadge, badgeLp);

        // Live waiting status pill with subtle spinner (no countdown timer)
        waitingPill = new LinearLayout(activity);
        waitingPill.setOrientation(LinearLayout.HORIZONTAL);
        waitingPill.setGravity(Gravity.CENTER_VERTICAL);
        waitingPill.setPadding(dp(density, 14), dp(density, 12), dp(density, 14), dp(density, 12));
        GradientDrawable pillBg = new GradientDrawable();
        pillBg.setCornerRadius(dp(density, 14));
        pillBg.setColor(ContextCompat.getColor(activity, R.color.piulink_blue_soft));
        pillBg.setStroke(Math.max(1, dp(density, 1)),
                ContextCompat.getColor(activity, R.color.airbuddy_glass_rim_subtle));
        waitingPill.setBackground(pillBg);

        ProgressBar spinner = new ProgressBar(activity, null, android.R.attr.progressBarStyleSmall);
        spinner.setIndeterminate(true);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
            spinner.setIndeterminateTintList(ColorStateList.valueOf(
                    ContextCompat.getColor(activity, R.color.piulink_blue)));
        }
        LinearLayout.LayoutParams spinnerLp = new LinearLayout.LayoutParams(dp(density, 18), dp(density, 18));
        spinnerLp.setMarginEnd(dp(density, 10));
        waitingPill.addView(spinner, spinnerLp);

        waitingLabel = new TextView(activity);
        waitingLabel.setText(R.string.device_approval_waiting);
        waitingLabel.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f);
        waitingLabel.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        waitingLabel.setTextColor(ContextCompat.getColor(activity, R.color.piulink_text_primary));
        waitingPill.addView(waitingLabel, new LinearLayout.LayoutParams(
                0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        LinearLayout.LayoutParams pillLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        pillLp.topMargin = dp(density, 14);
        root.addView(waitingPill, pillLp);

        // Password section (hidden while resolving/connecting, revealed seamlessly in-place on approval waiting)
        passwordSection = new LinearLayout(activity);
        passwordSection.setOrientation(LinearLayout.VERTICAL);

        // Divider: "或输入主机连接密码直接连接"
        LinearLayout dividerRow = new LinearLayout(activity);
        dividerRow.setOrientation(LinearLayout.HORIZONTAL);
        dividerRow.setGravity(Gravity.CENTER_VERTICAL);
        LinearLayout.LayoutParams dividerRowLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        dividerRowLp.topMargin = dp(density, 18);
        dividerRowLp.bottomMargin = dp(density, 12);

        View leftLine = new View(activity);
        leftLine.setBackgroundColor(ContextCompat.getColor(activity, R.color.piulink_divider));
        dividerRow.addView(leftLine, new LinearLayout.LayoutParams(0, Math.max(1, dp(density, 1)), 1f));

        TextView dividerText = new TextView(activity);
        dividerText.setText(R.string.device_approval_divider);
        dividerText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
        dividerText.setTextColor(ContextCompat.getColor(activity, R.color.piulink_text_secondary));
        dividerText.setPadding(dp(density, 10), 0, dp(density, 10), 0);
        dividerRow.addView(dividerText, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        View rightLine = new View(activity);
        rightLine.setBackgroundColor(ContextCompat.getColor(activity, R.color.piulink_divider));
        dividerRow.addView(rightLine, new LinearLayout.LayoutParams(0, Math.max(1, dp(density, 1)), 1f));

        passwordSection.addView(dividerRow, dividerRowLp);

        // Password input container with show/hide toggle
        LinearLayout passwordBox = new LinearLayout(activity);
        passwordBox.setOrientation(LinearLayout.HORIZONTAL);
        passwordBox.setGravity(Gravity.CENTER_VERTICAL);
        passwordBox.setPadding(dp(density, 12), dp(density, 4), dp(density, 6), dp(density, 4));
        GradientDrawable inputBg = new GradientDrawable();
        inputBg.setCornerRadius(dp(density, 12));
        inputBg.setColor(ContextCompat.getColor(activity, R.color.airbuddy_input_fill));
        inputBg.setStroke(Math.max(1, dp(density, 1)),
                ContextCompat.getColor(activity, R.color.airbuddy_input_rim));
        passwordBox.setBackground(inputBg);

        passwordInput = new EditText(activity);
        passwordInput.setBackground(null);
        passwordInput.setSingleLine(true);
        passwordInput.setEllipsize(TextUtils.TruncateAt.END);
        passwordInput.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        passwordInput.setTransformationMethod(PasswordTransformationMethod.getInstance());
        passwordInput.setFilters(new InputFilter[] { new InputFilter.LengthFilter(128) });
        passwordInput.setSaveEnabled(false);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            passwordInput.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
        }
        passwordInput.setHint(R.string.device_approval_password_placeholder);
        passwordInput.setTextColor(ContextCompat.getColor(activity, R.color.piulink_text_primary));
        passwordInput.setHintTextColor(ContextCompat.getColor(activity, R.color.piulink_text_secondary));
        passwordInput.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
        passwordInput.setMinHeight(dp(density, 42));
        passwordInput.setOnFocusChangeListener((v, hasFocus) -> inputBg.setStroke(
                hasFocus ? Math.max(2, Math.round(2.5f * density)) : Math.max(1, dp(density, 1)),
                ContextCompat.getColor(activity, hasFocus ? R.color.piulink_focus : R.color.airbuddy_input_rim)));
        passwordInput.setImeOptions(EditorInfo.IME_ACTION_DONE | EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        passwordInput.setOnEditorActionListener((v, actionId, event) -> {
            if (actionId == EditorInfo.IME_ACTION_DONE) {
                triggerSubmit();
                return true;
            }
            return false;
        });
        passwordBox.addView(passwordInput, new LinearLayout.LayoutParams(
                0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        togglePasswordButton = new TextView(activity);
        togglePasswordButton.setText(R.string.access_show);
        togglePasswordButton.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        togglePasswordButton.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        togglePasswordButton.setTextColor(ContextCompat.getColor(activity, R.color.piulink_blue));
        togglePasswordButton.setGravity(Gravity.CENTER);
        togglePasswordButton.setPadding(dp(density, 8), dp(density, 6), dp(density, 8), dp(density, 6));
        togglePasswordButton.setFocusable(true);
        togglePasswordButton.setBackgroundResource(R.drawable.bg_dialog_choice);
        togglePasswordButton.setOnClickListener(v -> togglePasswordVisibility());
        FluidMotion.installPressSpring(togglePasswordButton);
        passwordBox.addView(togglePasswordButton, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        passwordSection.addView(passwordBox, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        TextView trustHintView = new TextView(activity);
        trustHintView.setText(R.string.device_approval_trust_hint);
        trustHintView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
        trustHintView.setTextColor(ContextCompat.getColor(activity, R.color.piulink_text_secondary));
        LinearLayout.LayoutParams hintLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        hintLp.topMargin = dp(density, 6);
        passwordSection.addView(trustHintView, hintLp);

        // Inline error message
        errorView = new TextView(activity);
        errorView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        errorView.setTextColor(ContextCompat.getColor(activity, R.color.piulink_danger));
        errorView.setVisibility(View.GONE);
        LinearLayout.LayoutParams errorLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        errorLp.topMargin = dp(density, 8);
        passwordSection.addView(errorView, errorLp);

        // Primary button: "使用密码连接"
        submitButton = new Button(activity);
        submitButton.setText(R.string.device_approval_password_submit);
        submitButton.setAllCaps(false);
        submitButton.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f);
        submitButton.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        submitButton.setTextColor(ContextCompat.getColor(activity, R.color.piulink_on_accent));
        submitButton.setBackgroundResource(R.drawable.bg_dialog_primary);
        submitButton.setMinHeight(dp(density, 46));
        submitButton.setMinimumHeight(dp(density, 46));
        submitButton.setStateListAnimator(null);
        submitButton.setOnClickListener(v -> triggerSubmit());
        FluidMotion.installPressSpring(submitButton);
        LinearLayout.LayoutParams submitLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        submitLp.topMargin = dp(density, 14);
        passwordSection.addView(submitButton, submitLp);

        root.addView(passwordSection, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        // Secondary button: "取消连接"
        cancelButton = new Button(activity);
        cancelButton.setText(R.string.device_approval_cancel);
        cancelButton.setAllCaps(false);
        cancelButton.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14.5f);
        cancelButton.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        cancelButton.setTextColor(ContextCompat.getColor(activity, R.color.piulink_text_primary));
        StateListDrawable cancelStates = new StateListDrawable();
        GradientDrawable cancelFocused = new GradientDrawable();
        cancelFocused.setCornerRadius(dp(density, 12));
        cancelFocused.setColor(ContextCompat.getColor(activity, R.color.piulink_surface_pressed));
        cancelFocused.setStroke(Math.max(2, dp(density, 3)),
                ContextCompat.getColor(activity, R.color.piulink_focus));
        cancelStates.addState(new int[] { android.R.attr.state_focused }, cancelFocused);
        GradientDrawable cancelPressed = new GradientDrawable();
        cancelPressed.setCornerRadius(dp(density, 12));
        cancelPressed.setColor(ContextCompat.getColor(activity, R.color.piulink_surface_pressed));
        cancelPressed.setStroke(Math.max(1, dp(density, 1)),
                ContextCompat.getColor(activity, R.color.airbuddy_glass_rim_strong));
        cancelStates.addState(new int[] { android.R.attr.state_pressed }, cancelPressed);
        GradientDrawable cancelBg = new GradientDrawable();
        cancelBg.setCornerRadius(dp(density, 12));
        cancelBg.setColor(ContextCompat.getColor(activity, R.color.piulink_surface_secondary));
        cancelBg.setStroke(Math.max(1, dp(density, 1)),
                ContextCompat.getColor(activity, R.color.airbuddy_input_rim));
        cancelStates.addState(new int[] {}, cancelBg);
        cancelButton.setBackground(cancelStates);
        cancelButton.setMinHeight(dp(density, 44));
        cancelButton.setMinimumHeight(dp(density, 44));
        cancelButton.setStateListAnimator(null);
        FluidMotion.installPressSpring(cancelButton);
        LinearLayout.LayoutParams cancelLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        cancelLp.topMargin = dp(density, 10);
        root.addView(cancelButton, cancelLp);

        ScrollView scroll = new ScrollView(activity);
        scroll.setFillViewport(true);
        scroll.addView(root, new ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        updateHost(hostName, fingerprint);
        setConnectingMode(connecting, statusMessage);

        AlertDialog created = new TouchDialog(activity)
                .setTitle(R.string.device_host_identity)
                .setView(scroll)
                .setOnCancelListener(d -> {
                    if (!dismissedProgrammatically && this.listener != null) {
                        this.listener.onCancel();
                    }
                })
                .create();
        created.setCanceledOnTouchOutside(false);
        this.dialog = created;
        cancelButton.setOnClickListener(v -> this.dialog.cancel());
    }

    public static HostApprovalDialog show(Activity activity, String hostName, String fingerprint, Listener listener) {
        HostApprovalDialog wrapper = new HostApprovalDialog(activity, hostName, fingerprint, false, null, listener);
        if (!activity.isFinishing() && !activity.isDestroyed()) {
            wrapper.dialog.show();
        }
        return wrapper;
    }

    public static HostApprovalDialog showConnecting(Activity activity, String hostName, String fingerprint,
                                                    String statusMessage, Listener listener) {
        HostApprovalDialog wrapper = new HostApprovalDialog(activity, hostName, fingerprint, true, statusMessage, listener);
        if (!activity.isFinishing() && !activity.isDestroyed()) {
            wrapper.dialog.show();
        }
        return wrapper;
    }

    public void setListener(Listener listener) {
        this.listener = listener;
    }

    public void setWaitingForOwner(boolean waiting) {
        waitingPill.setVisibility(waiting ? View.VISIBLE : View.GONE);
    }

    public void setConnectingMode(boolean connecting, String statusMessage) {
        this.connectingMode = connecting;
        setWaitingForOwner(true);
        if (connecting) {
            passwordSection.setVisibility(View.GONE);
            updateStatusMessage(statusMessage != null && !statusMessage.trim().isEmpty()
                    ? statusMessage
                    : activity.getString(R.string.msg_add_pc));
        } else {
            waitingLabel.setText(R.string.device_approval_waiting);
            passwordSection.setVisibility(View.VISIBLE);
        }
    }

    public void updateStatusMessage(String statusMessage) {
        if (connectingMode && statusMessage != null && !statusMessage.trim().isEmpty()) {
            waitingLabel.setText(statusMessage.trim());
        }
    }

    public void updateHost(String hostName, String fingerprint) {
        String displayHost = (hostName != null && !hostName.trim().isEmpty())
                ? hostName.trim()
                : activity.getString(R.string.device_host_identity);
        hostNameView.setText(displayHost);
        String shortFp = DeviceAccessFlow.shortFingerprint(fingerprint);
        if (!shortFp.isEmpty()) {
            fingerprintBadge.setText(activity.getString(R.string.device_approval_fingerprint_badge, shortFp));
            fingerprintBadge.setVisibility(View.VISIBLE);
        } else {
            fingerprintBadge.setVisibility(View.GONE);
        }
    }

    public void setPasswordBusy(boolean busy) {
        passwordBusy = busy;
        submitButton.setEnabled(!busy);
        submitButton.setAlpha(busy ? 0.65f : 1f);
        submitButton.setText(busy
                ? R.string.device_approval_password_verifying
                : R.string.device_approval_password_submit);
        if (busy) {
            errorView.setVisibility(View.GONE);
        }
    }

    public void showPasswordError(String message, boolean clearAndRefocus) {
        setPasswordBusy(false);
        if (message != null && !message.isEmpty()) {
            errorView.setText(message);
            errorView.setVisibility(View.VISIBLE);
        } else {
            errorView.setVisibility(View.GONE);
        }
        if (clearAndRefocus) {
            passwordInput.setText("");
            passwordInput.requestFocus();
            passwordInput.post(() -> {
                if (!activity.isFinishing() && !activity.isDestroyed() && dialog.isShowing()) {
                    InputMethodManager imm = (InputMethodManager) activity.getSystemService(Context.INPUT_METHOD_SERVICE);
                    if (imm != null) {
                        imm.showSoftInput(passwordInput, InputMethodManager.SHOW_IMPLICIT);
                    }
                }
            });
        }
    }

    public boolean isShowing() {
        return dialog != null && dialog.isShowing();
    }

    public void dismissSilently() {
        dismissedProgrammatically = true;
        passwordInput.setText("");
        if (dialog != null && dialog.isShowing()) {
            try {
                dialog.dismiss();
            } catch (IllegalArgumentException ignored) {
            }
        }
    }

    private void togglePasswordVisibility() {
        passwordVisible = !passwordVisible;
        passwordInput.setTransformationMethod(passwordVisible ? null : PasswordTransformationMethod.getInstance());
        passwordInput.setSelection(passwordInput.length());
        togglePasswordButton.setText(passwordVisible ? R.string.access_hide : R.string.access_show);
    }

    private void triggerSubmit() {
        if (passwordBusy) return;
        String password = passwordInput.getText().toString();
        if (password.isEmpty()) {
            showPasswordError(activity.getString(R.string.device_approval_password_placeholder), false);
            passwordInput.requestFocus();
            return;
        }
        errorView.setVisibility(View.GONE);
        if (listener != null) {
            listener.onSubmitPassword(password);
        }
    }

    private static int dp(float density, int value) {
        return Math.round(value * density);
    }
}
