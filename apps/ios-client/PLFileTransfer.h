#import <UIKit/UIKit.h>

@class TemporaryHost;

NS_ASSUME_NONNULL_BEGIN

typedef uint16_t (^PLTransferTunnelPortBlock)(NSString *hostID);

/// Native iOS/iPadOS bidirectional file transfer modal:
/// - Upload local files via UIDocumentPickerViewController (pl_mobile_send_file)
/// - Browse remote PC roots/directories (pl_mobile_transfer_roots / pl_mobile_transfer_list)
/// - Download remote files to app Documents/PiuLinkDownloads and open Share Sheet
///   (pl_mobile_transfer_download), works both from Main App and in-stream without disconnecting.
@interface PLFileTransferViewController : UITableViewController

+ (void)presentFrom:(UIViewController *)owner
               host:(TemporaryHost *)host
             source:(nullable UIView *)source
         tunnelPort:(nullable PLTransferTunnelPortBlock)tunnelPort;

@end

NS_ASSUME_NONNULL_END
