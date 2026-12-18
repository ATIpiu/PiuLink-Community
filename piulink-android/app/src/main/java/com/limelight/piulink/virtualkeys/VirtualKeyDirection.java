package com.limelight.piulink.virtualkeys;

/**
 * Pure 8-direction sector classifier for the virtual WASD / Arrow wheel.
 * Uses a 22% center deadzone and sin(22.5°) ≈ 0.3827 axis threshold so each of the
 * 8 directions (N, NE, E, SE, S, SW, W, NW) spans an equal 45° sector.
 */
public final class VirtualKeyDirection {
    public static final float DEADZONE_RATIO = 0.22f;
    public static final float AXIS_THRESHOLD = 0.3827f;

    public static final int DIRECTION_NONE = -1;
    public static final int DIRECTION_UP = 0;
    public static final int DIRECTION_UP_RIGHT = 1;
    public static final int DIRECTION_RIGHT = 2;
    public static final int DIRECTION_DOWN_RIGHT = 3;
    public static final int DIRECTION_DOWN = 4;
    public static final int DIRECTION_DOWN_LEFT = 5;
    public static final int DIRECTION_LEFT = 6;
    public static final int DIRECTION_UP_LEFT = 7;

    private VirtualKeyDirection() {}

    /**
     * Classifies a touch offset into one of 8 equal 45-degree sectors (clockwise from up),
     * or {@link #DIRECTION_NONE} inside the center deadzone.
     */
    public static int computeSector(float dx, float dy, float radius) {
        if (radius <= 0f) {
            return DIRECTION_NONE;
        }
        double dist = Math.hypot(dx, dy);
        if (dist < radius * DEADZONE_RATIO || dist == 0.0) {
            return DIRECTION_NONE;
        }
        double angle = Math.toDegrees(Math.atan2(dy, dx));
        int sector = (int) Math.round(angle / 45.0);
        sector = ((sector % 8) + 8) % 8; // 0 = right, 1 = down-right, ... 6 = up, 7 = up-right
        return (sector + 2) % 8; // 0 = up, 1 = up-right, ... 4 = down, ... 7 = up-left
    }

    public static final class State {
        public static final State NONE = new State(false, false, false, false);

        public final boolean up;
        public final boolean down;
        public final boolean left;
        public final boolean right;

        public State(boolean up, boolean down, boolean left, boolean right) {
            this.up = up;
            this.down = down;
            this.left = left;
            this.right = right;
        }

        public boolean isIdle() {
            return !up && !down && !left && !right;
        }

        @Override
        public boolean equals(Object o) {
            if (this == o) return true;
            if (!(o instanceof State)) return false;
            State other = (State) o;
            return up == other.up && down == other.down && left == other.left && right == other.right;
        }

        @Override
        public int hashCode() {
            int result = up ? 1 : 0;
            result = 31 * result + (down ? 1 : 0);
            result = 31 * result + (left ? 1 : 0);
            result = 31 * result + (right ? 1 : 0);
            return result;
        }
    }

    public static State compute(float dx, float dy, float radius) {
        if (radius <= 0f) {
            return State.NONE;
        }
        double dist = Math.hypot(dx, dy);
        if (dist < radius * DEADZONE_RATIO || dist == 0.0) {
            return State.NONE;
        }
        double ux = dx / dist;
        double uy = dy / dist;
        boolean up = uy <= -AXIS_THRESHOLD;
        boolean down = uy >= AXIS_THRESHOLD;
        boolean left = ux <= -AXIS_THRESHOLD;
        boolean right = ux >= AXIS_THRESHOLD;
        return new State(up, down, left, right);
    }
}
