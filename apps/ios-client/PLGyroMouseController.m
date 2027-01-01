#import "PLGyroMouseController.h"
#import "PLStreamEngine.h"
#import <CoreMotion/CoreMotion.h>
#import <os/lock.h>
#include <math.h>

NSString *const PLGyroMouseEnabledKey = @"PiuLink.GyroMouseEnabled";
NSString *const PLGyroMouseSensitivityKey = @"PiuLink.GyroMouseSensitivity";
NSString *const PLGyroMouseInvertXKey = @"PiuLink.GyroMouseInvertX";
NSString *const PLGyroMouseInvertYKey = @"PiuLink.GyroMouseInvertY";

const double PLGyroMouseSensitivityMin = 0.2;
const double PLGyroMouseSensitivityMax = 5.0;
const double PLGyroMouseSensitivityDefault = 1.5;

static const NSTimeInterval kPLGyroUpdateInterval = 0.01;       // 100 Hz
static const double kPLGyroDeadzoneRadPerSec = 0.03;            // rad/s
static const double kPLGyroBasePixelsPerRadian = 1030.0;        // ~18 px/deg
static const double kPLGyroMinDtSec = 0.001;
static const double kPLGyroMaxDtSec = 0.05;

static inline double PLClampGyroSensitivity(double value) {
    if (isnan(value) || isinf(value)) return PLGyroMouseSensitivityDefault;
    return fmax(PLGyroMouseSensitivityMin, fmin(PLGyroMouseSensitivityMax, value));
}

@implementation PLGyroMouseController {
#if !TARGET_OS_TV
    CMMotionManager *_motionManager;
    NSOperationQueue *_motionQueue;
#endif
    os_unfair_lock _lock;
    double _sensitivity;
    BOOL _invertX;
    BOOL _invertY;
    BOOL _running;
    BOOL _paused;
    UIInterfaceOrientation _orientation;
    double _accumX;
    double _accumY;
    NSTimeInterval _lastTimestamp;
}

+ (BOOL)isGyroAvailable {
#if TARGET_OS_TV
    return NO;
#else
    static BOOL available = NO;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        CMMotionManager *probe = [[CMMotionManager alloc] init];
        available = probe.isGyroAvailable;
    });
    return available;
#endif
}

+ (BOOL)savedEnabled {
    return [NSUserDefaults.standardUserDefaults boolForKey:PLGyroMouseEnabledKey];
}

+ (void)setSavedEnabled:(BOOL)enabled {
    [NSUserDefaults.standardUserDefaults setBool:enabled forKey:PLGyroMouseEnabledKey];
}

+ (double)savedSensitivity {
    NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
    if ([defaults objectForKey:PLGyroMouseSensitivityKey] == nil) {
        return PLGyroMouseSensitivityDefault;
    }
    return PLClampGyroSensitivity([defaults doubleForKey:PLGyroMouseSensitivityKey]);
}

+ (void)setSavedSensitivity:(double)sensitivity {
    double clamped = PLClampGyroSensitivity(sensitivity);
    [NSUserDefaults.standardUserDefaults setDouble:clamped forKey:PLGyroMouseSensitivityKey];
}

+ (BOOL)savedInvertX {
    return [NSUserDefaults.standardUserDefaults boolForKey:PLGyroMouseInvertXKey];
}

+ (void)setSavedInvertX:(BOOL)invertX {
    [NSUserDefaults.standardUserDefaults setBool:invertX forKey:PLGyroMouseInvertXKey];
}

+ (BOOL)savedInvertY {
    return [NSUserDefaults.standardUserDefaults boolForKey:PLGyroMouseInvertYKey];
}

+ (void)setSavedInvertY:(BOOL)invertY {
    [NSUserDefaults.standardUserDefaults setBool:invertY forKey:PLGyroMouseInvertYKey];
}

- (instancetype)init {
    self = [super init];
    if (self) {
        _lock = OS_UNFAIR_LOCK_INIT;
        _sensitivity = PLGyroMouseSensitivityDefault;
        _orientation = UIInterfaceOrientationUnknown;
#if !TARGET_OS_TV
        _motionManager = [[CMMotionManager alloc] init];
        _motionQueue = [[NSOperationQueue alloc] init];
        _motionQueue.name = @"labs.atipiu.piulink.gyro-mouse";
        _motionQueue.maxConcurrentOperationCount = 1;
        _motionQueue.qualityOfService = NSQualityOfServiceUserInteractive;
#endif
        [self reloadSettingsFromDefaults];
    }
    return self;
}

- (void)dealloc {
    [self stop];
}

- (double)sensitivity {
    os_unfair_lock_lock(&_lock);
    double val = _sensitivity;
    os_unfair_lock_unlock(&_lock);
    return val;
}

- (void)setSensitivity:(double)sensitivity {
    double clamped = PLClampGyroSensitivity(sensitivity);
    os_unfair_lock_lock(&_lock);
    _sensitivity = clamped;
    os_unfair_lock_unlock(&_lock);
}

- (BOOL)invertX {
    os_unfair_lock_lock(&_lock);
    BOOL val = _invertX;
    os_unfair_lock_unlock(&_lock);
    return val;
}

- (void)setInvertX:(BOOL)invertX {
    os_unfair_lock_lock(&_lock);
    _invertX = invertX;
    os_unfair_lock_unlock(&_lock);
}

- (BOOL)invertY {
    os_unfair_lock_lock(&_lock);
    BOOL val = _invertY;
    os_unfair_lock_unlock(&_lock);
    return val;
}

- (void)setInvertY:(BOOL)invertY {
    os_unfair_lock_lock(&_lock);
    _invertY = invertY;
    os_unfair_lock_unlock(&_lock);
}

- (BOOL)isRunning {
    os_unfair_lock_lock(&_lock);
    BOOL val = _running;
    os_unfair_lock_unlock(&_lock);
    return val;
}

- (BOOL)isPaused {
    os_unfair_lock_lock(&_lock);
    BOOL val = _paused;
    os_unfair_lock_unlock(&_lock);
    return val;
}

- (void)reloadSettingsFromDefaults {
    double sens = [PLGyroMouseController savedSensitivity];
    BOOL invX = [PLGyroMouseController savedInvertX];
    BOOL invY = [PLGyroMouseController savedInvertY];
    os_unfair_lock_lock(&_lock);
    _sensitivity = sens;
    _invertX = invX;
    _invertY = invY;
    os_unfair_lock_unlock(&_lock);
}

- (void)updateInterfaceOrientation:(UIInterfaceOrientation)orientation {
    os_unfair_lock_lock(&_lock);
    if (_orientation != orientation) {
        _orientation = orientation;
        _accumX = 0.0;
        _accumY = 0.0;
        _lastTimestamp = 0.0;
    }
    os_unfair_lock_unlock(&_lock);
}

- (void)start {
#if TARGET_OS_TV
    return;
#else
    CMMotionManager *manager = _motionManager;
    @synchronized (manager) {
        if (!manager.isGyroAvailable) {
            return;
        }
        os_unfair_lock_lock(&_lock);
        if (_running) {
            _paused = NO;
            _accumX = 0.0;
            _accumY = 0.0;
            _lastTimestamp = 0.0;
            os_unfair_lock_unlock(&_lock);
            return;
        }
        _running = YES;
        _paused = NO;
        _accumX = 0.0;
        _accumY = 0.0;
        _lastTimestamp = 0.0;
        os_unfair_lock_unlock(&_lock);

        manager.gyroUpdateInterval = kPLGyroUpdateInterval;
        __weak typeof(self) weakSelf = self;
        [manager startGyroUpdatesToQueue:_motionQueue
                             withHandler:^(CMGyroData * _Nullable gyroData, NSError * _Nullable error) {
            if (error != nil || gyroData == nil) {
                return;
            }
            [weakSelf handleGyroData:gyroData];
        }];
    }
#endif
}

- (void)stop {
#if !TARGET_OS_TV
    CMMotionManager *manager = _motionManager;
    @synchronized (manager) {
        os_unfair_lock_lock(&_lock);
        BOOL wasRunning = _running;
        _running = NO;
        _paused = NO;
        _accumX = 0.0;
        _accumY = 0.0;
        _lastTimestamp = 0.0;
        os_unfair_lock_unlock(&_lock);

        if (wasRunning || manager.isGyroActive) {
            [manager stopGyroUpdates];
        }
    }
#endif
}

- (void)pause {
    os_unfair_lock_lock(&_lock);
    _paused = YES;
    _accumX = 0.0;
    _accumY = 0.0;
    _lastTimestamp = 0.0;
    os_unfair_lock_unlock(&_lock);
}

- (void)resume {
    os_unfair_lock_lock(&_lock);
    _paused = NO;
    _accumX = 0.0;
    _accumY = 0.0;
    _lastTimestamp = 0.0;
    os_unfair_lock_unlock(&_lock);
}

#if !TARGET_OS_TV
- (void)handleGyroData:(CMGyroData *)gyroData {
    CMRotationRate rate = gyroData.rotationRate;
    NSTimeInterval ts = gyroData.timestamp;

    short sendX = 0;
    short sendY = 0;

    os_unfair_lock_lock(&_lock);
    if (!_running || _paused) {
        os_unfair_lock_unlock(&_lock);
        return;
    }

    double dt = kPLGyroUpdateInterval;
    if (_lastTimestamp > 0.0) {
        double elapsed = ts - _lastTimestamp;
        if (elapsed >= kPLGyroMinDtSec && elapsed <= kPLGyroMaxDtSec) {
            dt = elapsed;
        }
    }
    _lastTimestamp = ts;

    // Orientation-aware mapping from device CMRotationRate (rad/s) to screen mouse axes:
    //   yawRight  > 0 => move mouse right (+dx)
    //   pitchDown > 0 => move mouse down  (+dy)
    double yawRight = 0.0;
    double pitchDown = 0.0;
    switch (_orientation) {
        case UIInterfaceOrientationPortrait:
            yawRight = -rate.y;
            pitchDown = -rate.x;
            break;
        case UIInterfaceOrientationPortraitUpsideDown:
            yawRight = rate.y;
            pitchDown = rate.x;
            break;
        case UIInterfaceOrientationLandscapeLeft:
            yawRight = rate.x;
            pitchDown = -rate.y;
            break;
        case UIInterfaceOrientationLandscapeRight:
            yawRight = -rate.x;
            pitchDown = rate.y;
            break;
        default:
            yawRight = -rate.x;
            pitchDown = rate.y;
            break;
    }

    if (fabs(yawRight) < kPLGyroDeadzoneRadPerSec) yawRight = 0.0;
    if (fabs(pitchDown) < kPLGyroDeadzoneRadPerSec) pitchDown = 0.0;

    if (yawRight != 0.0 || pitchDown != 0.0) {
        if (_invertX) yawRight = -yawRight;
        if (_invertY) pitchDown = -pitchDown;

        double scale = dt * kPLGyroBasePixelsPerRadian * _sensitivity;
        _accumX += yawRight * scale;
        _accumY += pitchDown * scale;

        double wholeX = trunc(_accumX);
        double wholeY = trunc(_accumY);
        if (wholeX != 0.0 || wholeY != 0.0) {
            _accumX -= wholeX;
            _accumY -= wholeY;
            sendX = (short)fmax(-32767.0, fmin(32767.0, wholeX));
            sendY = (short)fmax(-32767.0, fmin(32767.0, wholeY));
        }
    }
    os_unfair_lock_unlock(&_lock);

    if (sendX != 0 || sendY != 0) {
        PLSendMouseMoveEvent(sendX, sendY);
    }
}
#endif

@end
