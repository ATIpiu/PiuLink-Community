package com.limelight.binding.input;

import android.content.Context;
import android.hardware.Sensor;
import android.hardware.SensorEvent;
import android.hardware.SensorEventListener;
import android.hardware.SensorManager;
import android.os.Build;
import android.view.Display;
import android.view.Surface;
import android.view.WindowManager;

/**
 * Maps mobile device gyroscope angular velocity (rad/s) to relative PC mouse movement.
 * Supports all four display rotations, configurable deadzone, sensitivity scaling,
 * axis inversion, timestamp delta clamping, and sub-pixel fractional accumulation.
 */
public class GyroMouseController implements SensorEventListener {
    public interface MouseMoveListener {
        void onMouseMove(short dx, short dy);
    }

    public static final float DEFAULT_SENSITIVITY = 1.5f;
    public static final float MIN_SENSITIVITY = 0.2f;
    public static final float MAX_SENSITIVITY = 5.0f;
    public static final float DEFAULT_DEADZONE_RAD_S = 0.03f;
    public static final float BASE_PIXELS_PER_RADIAN = 600.0f;
    public static final float MIN_DT_SECONDS = 0.001f;
    public static final float MAX_DT_SECONDS = 0.05f;

    /** 100 Hz (10000 us) sampling rate, matching SENSOR_DELAY_GAME responsiveness. */
    private static final int SAMPLING_PERIOD_US = 10000;

    private final Context context;
    private final SensorManager sensorManager;
    private final Sensor gyroSensor;
    private final WindowManager windowManager;
    private final MouseMoveListener listener;

    private boolean enabled;
    private boolean started;
    private boolean registered;

    private float sensitivity = DEFAULT_SENSITIVITY;
    private float deadzoneRadPerSec = DEFAULT_DEADZONE_RAD_S;
    private boolean invertX;
    private boolean invertY;

    private long lastTimestampNs;
    private float accumX;
    private float accumY;
    private final short[] deltaScratch = new short[2];

    public GyroMouseController(Context context, MouseMoveListener listener) {
        this.context = context;
        this.listener = listener;
        if (context != null) {
            this.sensorManager = (SensorManager) context.getSystemService(Context.SENSOR_SERVICE);
            this.gyroSensor = sensorManager != null
                    ? sensorManager.getDefaultSensor(Sensor.TYPE_GYROSCOPE)
                    : null;
            this.windowManager = (WindowManager) context.getSystemService(Context.WINDOW_SERVICE);
        } else {
            this.sensorManager = null;
            this.gyroSensor = null;
            this.windowManager = null;
        }
    }

    /** Package-private constructor for pure JVM unit tests without Android framework services. */
    GyroMouseController(MouseMoveListener listener) {
        this.context = null;
        this.sensorManager = null;
        this.gyroSensor = null;
        this.windowManager = null;
        this.listener = listener;
    }

    public boolean hasGyroscope() {
        return gyroSensor != null;
    }

    public boolean isEnabled() {
        return enabled;
    }

    public boolean isRunning() {
        return registered;
    }

    public void setEnabled(boolean enabled) {
        if (this.enabled == enabled) {
            return;
        }
        this.enabled = enabled;
        reset();
        updateRegistration();
    }

    public void setSensitivity(float sensitivity) {
        this.sensitivity = clampSensitivity(sensitivity);
    }

    public float getSensitivity() {
        return sensitivity;
    }

    public void setDeadzone(float deadzoneRadPerSec) {
        this.deadzoneRadPerSec = Math.max(0.0f, deadzoneRadPerSec);
    }

    public float getDeadzone() {
        return deadzoneRadPerSec;
    }

    public void setInvertX(boolean invertX) {
        this.invertX = invertX;
    }

    public boolean isInvertX() {
        return invertX;
    }

    public void setInvertY(boolean invertY) {
        this.invertY = invertY;
    }

    public boolean isInvertY() {
        return invertY;
    }

    public void start() {
        started = true;
        reset();
        updateRegistration();
    }

    public void stop() {
        started = false;
        unregisterSensor();
        reset();
    }

    public void reset() {
        lastTimestampNs = 0L;
        accumX = 0.0f;
        accumY = 0.0f;
    }

    public static float clampSensitivity(float value) {
        if (Float.isNaN(value) || Float.isInfinite(value)) {
            return DEFAULT_SENSITIVITY;
        }
        return Math.max(MIN_SENSITIVITY, Math.min(MAX_SENSITIVITY, value));
    }

    private void updateRegistration() {
        if (started && enabled && gyroSensor != null && sensorManager != null) {
            if (!registered) {
                reset();
                registered = sensorManager.registerListener(this, gyroSensor, SAMPLING_PERIOD_US);
            }
        } else {
            unregisterSensor();
        }
    }

    private void unregisterSensor() {
        if (registered && sensorManager != null) {
            sensorManager.unregisterListener(this);
            registered = false;
        }
    }

    @SuppressWarnings("deprecation")
    private int resolveDisplayRotation() {
        if (context == null) {
            return Surface.ROTATION_0;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            try {
                Display display = context.getDisplay();
                if (display != null) {
                    return display.getRotation();
                }
            } catch (UnsupportedOperationException ignored) {
                // Non-visual context; fall back to WindowManager below.
            }
        }
        if (windowManager != null) {
            Display display = windowManager.getDefaultDisplay();
            if (display != null) {
                return display.getRotation();
            }
        }
        return Surface.ROTATION_0;
    }

    @Override
    public void onSensorChanged(SensorEvent event) {
        if (!enabled || !started || event == null || event.sensor == null
                || event.sensor.getType() != Sensor.TYPE_GYROSCOPE
                || event.values == null || event.values.length < 3) {
            return;
        }
        int rotation = resolveDisplayRotation();
        if (processGyroSample(event.values[0], event.values[1], event.values[2],
                event.timestamp, rotation, deltaScratch)) {
            if (listener != null) {
                listener.onMouseMove(deltaScratch[0], deltaScratch[1]);
            }
        }
    }

    @Override
    public void onAccuracyChanged(Sensor sensor, int accuracy) {
        // No-op.
    }

    /**
     * Pure-math gyroscope sample processor.
     *
     * @param wx              Angular velocity around device +X axis (rad/s)
     * @param wy              Angular velocity around device +Y axis (rad/s)
     * @param wz              Angular velocity around device +Z axis (rad/s)
     * @param timestampNs     Monotonic sensor timestamp in nanoseconds
     * @param displayRotation One of {@link Surface#ROTATION_0}, {@link Surface#ROTATION_90},
     *                        {@link Surface#ROTATION_180}, {@link Surface#ROTATION_270}
     * @param outDelta        Optional 2-element output array receiving {dx, dy}
     * @return {@code true} if a non-zero integer pixel delta was produced
     */
    public boolean processGyroSample(float wx, float wy, float wz,
                                     long timestampNs, int displayRotation,
                                     short[] outDelta) {
        if (!Float.isFinite(wx) || !Float.isFinite(wy)) {
            return false;
        }
        if (lastTimestampNs == 0L) {
            lastTimestampNs = timestampNs;
            return false;
        }

        long deltaNs = timestampNs - lastTimestampNs;
        if (deltaNs <= 0L) {
            return false;
        }
        lastTimestampNs = timestampNs;

        float dt = deltaNs * 1.0e-9f;
        if (dt < MIN_DT_SECONDS) {
            dt = MIN_DT_SECONDS;
        } else if (dt > MAX_DT_SECONDS) {
            dt = MAX_DT_SECONDS;
        }

        // Map device-frame angular velocities (wx, wy) to screen-frame (yaw, pitch).
        // yawRate: angular velocity around screen +Y (up). Negative yaw = turning right -> +dx.
        // pitchRate: angular velocity around screen +X (right). Positive pitch = tilting up -> -dy.
        final float yawRate;
        final float pitchRate;
        switch (displayRotation) {
            case Surface.ROTATION_90:
                yawRate = wx;
                pitchRate = -wy;
                break;
            case Surface.ROTATION_180:
                yawRate = -wy;
                pitchRate = -wx;
                break;
            case Surface.ROTATION_270:
                yawRate = -wx;
                pitchRate = wy;
                break;
            case Surface.ROTATION_0:
            default:
                yawRate = wy;
                pitchRate = wx;
                break;
        }

        float moveX = applyDeadzone(-yawRate, deadzoneRadPerSec);
        float moveY = applyDeadzone(-pitchRate, deadzoneRadPerSec);

        if (invertX) {
            moveX = -moveX;
        }
        if (invertY) {
            moveY = -moveY;
        }

        if (moveX == 0.0f && moveY == 0.0f) {
            return false;
        }

        float scale = dt * BASE_PIXELS_PER_RADIAN * sensitivity;
        accumX += moveX * scale;
        accumY += moveY * scale;

        int dxInt = (int) accumX;
        int dyInt = (int) accumY;
        if (dxInt == 0 && dyInt == 0) {
            return false;
        }

        accumX -= dxInt;
        accumY -= dyInt;

        short dx = clampToShort(dxInt);
        short dy = clampToShort(dyInt);

        if (outDelta != null && outDelta.length >= 2) {
            outDelta[0] = dx;
            outDelta[1] = dy;
        }
        return true;
    }

    static float applyDeadzone(float rate, float deadzone) {
        float abs = Math.abs(rate);
        if (abs <= deadzone) {
            return 0.0f;
        }
        return Math.copySign(abs - deadzone, rate);
    }

    static short clampToShort(int value) {
        if (value > Short.MAX_VALUE) {
            return Short.MAX_VALUE;
        }
        if (value < Short.MIN_VALUE) {
            return Short.MIN_VALUE;
        }
        return (short) value;
    }
}
