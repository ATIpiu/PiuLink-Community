#import <UIKit/UIKit.h>

@class TemporaryHost;
@class StreamConfiguration;

NS_ASSUME_NONNULL_BEGIN

typedef uint16_t (^PLStreamFileTunnelPortBlock)(NSString *hostUUID);

@interface PLStreamFileTransferViewController : UITableViewController
+ (void)presentFrom:(UIViewController *)presenter
               host:(TemporaryHost *)host
     fileTunnelPort:(nullable PLStreamFileTunnelPortBlock)tunnelPort;
+ (void)presentFrom:(UIViewController *)presenter
       streamConfig:(StreamConfiguration *)config;
@end

NS_ASSUME_NONNULL_END
