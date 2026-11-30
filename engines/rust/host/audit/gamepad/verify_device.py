import ctypes as c
import json
import os
from pathlib import Path
import subprocess as sp
import sys
import time

location = Path(os.environ["ProgramFiles"]) / "ATIPiu Labs/PiuLink Client/moonlight-qt"
with os.add_dll_directory(str(location)):
    sdl = c.CDLL(str(location / "SDL2.dll"))
p = c.c_void_p
i = c.c_int
b = c.c_uint8
f = c.c_float
s = c.c_int16

def bind(name, result, *arguments):
    fn = getattr(sdl, "SDL_" + name)
    fn.restype = result
    fn.argtypes = arguments
    return fn

hint = bind("SetHint", i, c.c_char_p, c.c_char_p)
hint(b"SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS", b"1")
hint(b"SDL_JOYSTICK_HIDAPI_PS4", b"1")
hint(b"SDL_JOYSTICK_HIDAPI_PS4_RUMBLE", b"1")
init = bind("Init", i, c.c_uint32)
assert init(0x2000) == 0
count = bind("NumJoysticks", i)
instance_id = bind("JoystickGetDeviceInstanceID", c.c_int32, i)
pump = bind("GameControllerUpdate", None)
open_pad = bind("GameControllerOpen", p, i)
close_pad = bind("GameControllerClose", None, p)
vendor = bind("GameControllerGetVendor", c.c_uint16, p)
attached = bind("GameControllerGetAttached", i, p)
button = bind("GameControllerGetButton", b, p, i)
axis = bind("GameControllerGetAxis", s, p, i)
enabled = bind("GameControllerSetSensorEnabled", i, p, i, i)
sensor = bind("GameControllerGetSensorData", i, p, i, c.POINTER(f), i)
rumble = bind("GameControllerRumble", i, p, c.c_uint16, c.c_uint16, c.c_uint32)
led = bind("GameControllerSetLED", i, p, b, b, b)
touch = bind("GameControllerGetTouchpadFinger", i, p, i, i, c.POINTER(b), c.POINTER(f), c.POINTER(f), c.POINTER(f))
pad = None
initial_devices = {instance_id(j) for j in range(count())}
proc = sp.Popen([str(Path(sys.argv[1]).resolve()), "--ds4-device"], stdout=sp.DEVNULL, stderr=sp.PIPE)
samples = []
sent = False
try:
    deadline = time.monotonic() + 7
    while time.monotonic() < deadline:
        pump()
        if not pad:
            for index in range(count()):
                if instance_id(index) in initial_devices:
                    continue
                opened = open_pad(index)
                if opened and vendor(opened) == 0x054c:
                    pad = opened
                    enabled(pad, 2, 1)
                    break
                if opened:
                    close_pad(opened)
        if pad and attached(pad):
            touching, x, y, pressure = b(), f(), f(), f()
            axes = (f * 3)()
            touch_status = touch(pad,0,0,c.byref(touching),c.byref(x),c.byref(y),c.byref(pressure))
            sensor_status = sensor(pad,2,axes,3)
            samples.append(dict(cross=button(pad, 0), leftX=axis(pad, 0),
                                touch=[touch_status,touching.value,x.value,y.value],
                                gyro=[sensor_status,*axes]))
            if not sent and samples[-1]["cross"] == 1:
                assert rumble(pad, 0x5500, 0x1900, 1000) == 0
                assert led(pad, 0x22, 0x77, 0xa4) == 0
                sent = True
        if proc.poll() is not None and (not pad or not attached(pad)):
            break
        time.sleep(.02)
    assert proc.wait(3) == 0, proc.stderr.read().decode(errors="replace")
    assert pad
    deadline = time.monotonic() + 2
    while attached(pad) and time.monotonic() < deadline:
        pump()
        time.sleep(.01)
    assert not attached(pad), "DualShock target remained attached after session cleanup"
finally:
    if proc.poll() is None:
        proc.kill()
        proc.wait()
    if pad:
        close_pad(pad)
pressed = next(v for v in samples if v["cross"] and v["leftX"] > 18000 and v["touch"][1] == 1
               and abs(v["touch"][2] - .25) < .1 and abs(v["touch"][3] - .68) < .1
               and v["gyro"][0] == 0 and abs(v["gyro"][1]) > .5)
assert any(not v["cross"] and v["touch"][1] == 0 for v in samples[samples.index(pressed)+1:])
result = dict(pressed=pressed, samples=len(samples), rumble=[85,25], lightbar=[34,119,164], released=True, unplugged=True)
print(result)
Path(sys.argv[2]).write_text(json.dumps(result, indent=2))
