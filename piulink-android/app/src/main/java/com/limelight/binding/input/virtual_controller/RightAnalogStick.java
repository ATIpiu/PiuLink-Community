/**
 * Created by Karim Mreisi.
 */

package com.limelight.binding.input.virtual_controller;

import android.content.Context;
import android.os.Handler;
import android.os.Looper;

import com.limelight.nvstream.input.ControllerPacket;

public class RightAnalogStick extends AnalogStick {
    private static final long MOUSE_LOOK_INTERVAL_MS = 16L;
    private static final float MOUSE_LOOK_SCALE = 24f;
    private final VirtualController stickController;
    private float lookX = 0f;
    private float lookY = 0f;
    private boolean lookActive = false;
    private final Handler lookHandler = new Handler(Looper.getMainLooper());
    private final Runnable lookTick = new Runnable() {
        @Override
        public void run() {
            if (!lookActive || !stickController.isRightStickMouseLook()) {
                lookActive = false;
                return;
            }
            short dx = (short) Math.round(lookX * MOUSE_LOOK_SCALE);
            short dy = (short) Math.round(-lookY * MOUSE_LOOK_SCALE);
            stickController.sendMouseLookMove(dx, dy);
            lookHandler.postDelayed(this, MOUSE_LOOK_INTERVAL_MS);
        }
    };

    public RightAnalogStick(final VirtualController controller, final Context context) {
        super(controller, context, EID_RS);
        this.stickController = controller;

        addAnalogStickListener(new AnalogStick.AnalogStickListener() {
            @Override
            public void onMovement(float x, float y) {
                if (controller.isRightStickMouseLook()) {
                    lookX = x;
                    lookY = y;
                    boolean moving = Math.abs(x) > 0.05f || Math.abs(y) > 0.05f;
                    if (moving && !lookActive) {
                        lookActive = true;
                        lookHandler.post(lookTick);
                    } else if (!moving && lookActive) {
                        lookActive = false;
                        lookHandler.removeCallbacks(lookTick);
                    }
                    return;
                }
                VirtualController.ControllerInputContext inputContext =
                        controller.getControllerInputContext();
                inputContext.rightStickX = (short) (x * 0x7FFE);
                inputContext.rightStickY = (short) (y * 0x7FFE);

                controller.sendControllerInputContext();
            }

            @Override
            public void onClick() {
            }

            @Override
            public void onDoubleClick() {
                VirtualController.ControllerInputContext inputContext =
                        controller.getControllerInputContext();
                inputContext.inputMap |= ControllerPacket.RS_CLK_FLAG;

                controller.sendControllerInputContext();
            }

            @Override
            public void onRevoke() {
                lookActive = false;
                lookX = 0f;
                lookY = 0f;
                lookHandler.removeCallbacks(lookTick);
                VirtualController.ControllerInputContext inputContext =
                        controller.getControllerInputContext();
                inputContext.inputMap &= ~ControllerPacket.RS_CLK_FLAG;

                controller.sendControllerInputContext();
            }
        });
    }
}
