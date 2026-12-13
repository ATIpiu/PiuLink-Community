package com.limelight.piulink.virtualkeys;

/**
 * Pure 8-direction sector classifier for the virtual WASD / Arrow wheel.
 * Uses a 22% center deadzone and sin(22.5°) ≈ 0.3827 axis threshold so each of the
 * 8 directions (N, NE, E, SE, S, SW, W, NW) spans an equal 45° sector.
 */
public final class VirtualKeyDirection {
    public static final float DEADZONE_RATIO = 0.22f;
    public static final float AXIS_THRESHOLD = 0.3827f;

    private VirtualKeyDirection() {}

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
