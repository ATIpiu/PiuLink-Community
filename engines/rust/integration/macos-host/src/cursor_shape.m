#import <AppKit/AppKit.h>
#include <stdint.h>

// Maps macOS currentSystemCursor to PiuLink standard cursor shape IDs (op = 5):
// 0=Arrow, 1=IBeam, 2=Hand, 3=SizeNS, 4=SizeWE, 7=SizeAll, 10=Cross, 11=No.
uint32_t pl_macos_current_cursor_shape(void) {
    @autoreleasepool {
        NSCursor *cur = [NSCursor currentSystemCursor];
        if (!cur) return 0;
        if ([cur isEqual:[NSCursor IBeamCursor]] || [cur isEqual:[NSCursor IBeamCursorForVerticalLayout]]) {
            return 1;
        }
        if ([cur isEqual:[NSCursor pointingHandCursor]]) {
            return 2;
        }
        if ([cur isEqual:[NSCursor resizeUpDownCursor]] ||
            [cur isEqual:[NSCursor resizeUpCursor]] ||
            [cur isEqual:[NSCursor resizeDownCursor]]) {
            return 3;
        }
        if ([cur isEqual:[NSCursor resizeLeftRightCursor]] ||
            [cur isEqual:[NSCursor resizeLeftCursor]] ||
            [cur isEqual:[NSCursor resizeRightCursor]]) {
            return 4;
        }
        if ([cur isEqual:[NSCursor openHandCursor]] || [cur isEqual:[NSCursor closedHandCursor]]) {
            return 7;
        }
        if ([cur isEqual:[NSCursor crosshairCursor]]) {
            return 10;
        }
        if ([cur isEqual:[NSCursor operationNotAllowedCursor]]) {
            return 11;
        }
        return 0;
    }
}
