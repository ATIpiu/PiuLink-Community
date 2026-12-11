#import <UIKit/UIKit.h>
void PLStartDiagnostics(void);
void PLConnectionFailed(NSString *stage, int errorCode);
void PLConnectionFailureDetail(NSString *stage, NSString *reason, NSString *symbol, int port, int elapsedMs, int errorCode);
void PLConfirmDiagnosticUpload(UIViewController *owner);
