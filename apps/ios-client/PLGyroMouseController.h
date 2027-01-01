#import <UIKit/UIKit.h>

NS_ASSUME_NONNULL_BEGIN

FOUNDATION_EXPORT NSString *const PLGyroMouseEnabledKey;
FOUNDATION_EXPORT NSString *const PLGyroMouseSensitivityKey;
FOUNDATION_EXPORT NSString *const PLGyroMouseInvertXKey;
FOUNDATION_EXPORT NSString *const PLGyroMouseInvertYKey;

FOUNDATION_EXPORT const double PLGyroMouseSensitivityMin;
FOUNDATION_EXPORT const double PLGyroMouseSensitivityMax;
FOUNDATION_EXPORT const double PLGyroMouseSensitivityDefault;

@interface PLGyroMouseController : NSObject

@property (nonatomic, assign) double sensitivity;
@property (nonatomic, assign) BOOL invertX;
@property (nonatomic, assign) BOOL invertY;
@property (nonatomic, assign, readonly, getter=isRunning) BOOL running;
@property (nonatomic, assign, readonly, getter=isPaused) BOOL paused;

+ (BOOL)isGyroAvailable;
+ (BOOL)savedEnabled;
+ (void)setSavedEnabled:(BOOL)enabled;
+ (double)savedSensitivity;
+ (void)setSavedSensitivity:(double)sensitivity;
+ (BOOL)savedInvertX;
+ (void)setSavedInvertX:(BOOL)invertX;
+ (BOOL)savedInvertY;
+ (void)setSavedInvertY:(BOOL)invertY;

- (void)reloadSettingsFromDefaults;
- (void)updateInterfaceOrientation:(UIInterfaceOrientation)orientation;
- (void)start;
- (void)stop;
- (void)pause;
- (void)resume;

@end

NS_ASSUME_NONNULL_END
