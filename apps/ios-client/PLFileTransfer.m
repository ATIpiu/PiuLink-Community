#import "PLFileTransfer.h"
#import "PLAndroidTheme.h"
#import "PLMobileBridge.h"
#import "TemporaryHost.h"
#import "CryptoManager.h"
#import "Utils.h"
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>

typedef int (*PLTransferActiveFn)(void *);
typedef void (*PLTransferProgressFn)(void *, uint64_t, uint64_t);

extern int pl_mobile_send_file(const char *, uint16_t, uint16_t, const uint8_t *, size_t,
    const uint8_t *, size_t, const uint8_t *, size_t, const char *, const char *,
    PLTransferActiveFn, PLTransferProgressFn, void *, char **);
extern char *pl_mobile_transfer_roots(const char *, uint16_t, const uint8_t *, size_t,
    const uint8_t *, size_t, const uint8_t *, size_t, char **);
extern char *pl_mobile_transfer_list(const char *, uint16_t, const uint8_t *, size_t,
    const uint8_t *, size_t, const uint8_t *, size_t, const char *, char **);
extern int pl_mobile_transfer_download(const char *, uint16_t, const uint8_t *, size_t,
    const uint8_t *, size_t, const uint8_t *, size_t, const char *, const char *,
    PLTransferActiveFn, PLTransferProgressFn, void *, char **);
extern void pl_tunnel_free_string(char *);

@interface PLTransferProgressState : NSObject
@property (nonatomic, strong) NSProgress *progress;
@property (nonatomic, weak) UIAlertController *alert;
@property (nonatomic, assign) BOOL isUpload;
@end

@implementation PLTransferProgressState
@end

static NSString *PLSanitizedDownloadFileName(NSString *rawName) {
    if (![rawName isKindOfClass:NSString.class]) return nil;
    NSString *base = rawName.lastPathComponent ?: @"";
    base = [[base stringByReplacingOccurrencesOfString:@"/" withString:@"_"]
            stringByReplacingOccurrencesOfString:@"\\" withString:@"_"];
    NSMutableString *clean = [NSMutableString stringWithCapacity:base.length];
    NSCharacterSet *controlChars = NSCharacterSet.controlCharacterSet;
    for (NSUInteger i = 0; i < base.length; i++) {
        unichar ch = [base characterAtIndex:i];
        if ([controlChars characterIsMember:ch]) continue;
        [clean appendFormat:@"%C", ch];
    }
    NSString *trimmed = [clean stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
    if (!trimmed.length || [trimmed isEqualToString:@"."] || [trimmed isEqualToString:@".."]) {
        return nil;
    }
    return trimmed;
}

static int PLTransferActiveCallback(void *opaque) {
    PLTransferProgressState *state = (__bridge PLTransferProgressState *)opaque;
    return !state.progress.isCancelled;
}

static void PLTransferProgressCallback(void *opaque, uint64_t done, uint64_t total) {
    PLTransferProgressState *state = (__bridge PLTransferProgressState *)opaque;
    state.progress.totalUnitCount = (int64_t)total;
    state.progress.completedUnitCount = (int64_t)done;
    dispatch_async(dispatch_get_main_queue(), ^{
        if (state.progress.isCancelled || !state.alert.presentingViewController) return;
        NSString *doneStr = [NSByteCountFormatter stringFromByteCount:(long long)done countStyle:NSByteCountFormatterCountStyleFile];
        if (total > 0) {
            NSString *totStr = [NSByteCountFormatter stringFromByteCount:(long long)total countStyle:NSByteCountFormatterCountStyleFile];
            state.alert.message = [NSString stringWithFormat:@"%@ / %@", doneStr, totStr];
        } else {
            state.alert.message = doneStr;
        }
    });
}

@interface PLFileTransferViewController () <UIDocumentPickerDelegate>
@property (nonatomic, strong) TemporaryHost *host;
@property (nonatomic, copy, nullable) PLTransferTunnelPortBlock tunnelPortBlock;
@end

@implementation PLFileTransferViewController {
    NSString *_normalizedHost;
    uint16_t _companionPort;
    NSData *_hostCert;
    NSData *_clientCert;
    NSData *_clientKey;
    NSString *_currentPath;
    NSString *_parentPath;
    NSArray<NSDictionary *> *_roots;
    NSArray<NSDictionary *> *_entries;
    NSString *_statusMessage;
    BOOL _loading;
}

+ (void)presentFrom:(UIViewController *)owner
               host:(TemporaryHost *)host
             source:(nullable UIView *)source
         tunnelPort:(nullable PLTransferTunnelPortBlock)tunnelPort {
    if (!owner || !host.uuid.length || !host.activeAddress.length || !host.serverCert.length) return;
    UIViewController *vc = owner;
    while (vc.presentedViewController && !vc.presentedViewController.isBeingDismissed) {
        vc = vc.presentedViewController;
    }
    PLFileTransferViewController *ctrl = [[PLFileTransferViewController alloc] initWithStyle:UITableViewStyleInsetGrouped];
    ctrl.host = host;
    ctrl.tunnelPortBlock = tunnelPort;
    UINavigationController *nav = [[UINavigationController alloc] initWithRootViewController:ctrl];
    nav.modalPresentationStyle = UIModalPresentationFormSheet;
    [vc presentViewController:nav animated:YES completion:nil];
}

- (void)viewDidLoad {
    [super viewDidLoad];
    self.title = @"文件传输";
    self.navigationItem.leftBarButtonItem = [[UIBarButtonItem alloc] initWithTitle:@"关闭"
                                                                             style:UIBarButtonItemStylePlain
                                                                            target:self
                                                                            action:@selector(closeTapped)];
    UIBarButtonItem *uploadBtn = [[UIBarButtonItem alloc] initWithTitle:@"上传文件"
                                                                  style:UIBarButtonItemStyleDone
                                                                 target:self
                                                                 action:@selector(uploadTapped)];
    UIBarButtonItem *refreshBtn = [[UIBarButtonItem alloc] initWithBarButtonSystemItem:UIBarButtonSystemItemRefresh
                                                                                target:self
                                                                                action:@selector(refreshTapped)];
    self.navigationItem.rightBarButtonItems = @[uploadBtn, refreshBtn];
    _statusMessage = @"正在连接电脑文件服务…";
    _loading = YES;
    [self bootstrapAndLoadRoots];
}

- (void)closeTapped {
    [self dismissViewControllerAnimated:YES completion:nil];
}

- (void)refreshTapped {
    if (_currentPath.length) {
        [self loadDirectory:_currentPath];
    } else {
        [self bootstrapAndLoadRoots];
    }
}

- (void)bootstrapAndLoadRoots {
    _loading = YES;
    _statusMessage = @"正在加载电脑目录…";
    [self.tableView reloadData];

    TemporaryHost *host = self.host;
    NSString *address = [Utils addressPortStringToAddress:host.activeAddress];
    NSString *normalized = [address.lowercaseString stringByTrimmingCharactersInSet:
        [NSCharacterSet characterSetWithCharactersInString:@"[]"]];
    uint16_t httpsPort = host.httpsPort;
    NSString *hostID = host.uuid;
    NSData *hostCert = host.serverCert;

    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        NSError *err = nil;
        NSData *clientCert = [CryptoManager readCertFromFile];
        NSData *clientKey = [CryptoManager readKeyFromFile];
        NSString *pin = MobileCertificatePin(hostCert, &err);
        uint16_t port = pin ? PLResolveCompanionPort(address, httpsPort, hostID, pin, clientCert, clientKey, &err) : 0;
        NSArray<NSDictionary *> *roots = nil;
        NSString *errorText = nil;
        if (port > 0) {
            char *rawErr = NULL;
            char *rawJson = pl_mobile_transfer_roots(normalized.UTF8String, port,
                hostCert.bytes, hostCert.length, clientCert.bytes, clientCert.length,
                clientKey.bytes, clientKey.length, &rawErr);
            if (rawJson) {
                NSData *jsonData = rawJson != NULL ? [NSData dataWithBytes:rawJson length:strlen(rawJson)] : nil;
                pl_tunnel_free_string(rawJson);
                NSDictionary *obj = jsonData != nil
                    ? [NSJSONSerialization JSONObjectWithData:jsonData options:0 error:nil]
                    : nil;
                if ([obj isKindOfClass:NSDictionary.class] && [obj[@"roots"] isKindOfClass:NSArray.class]) {
                    roots = obj[@"roots"];
                } else {
                    errorText = @"电脑返回的目录格式无效。";
                }
            } else {
                errorText = rawErr ? [NSString stringWithUTF8String:rawErr] : @"无法连接电脑文件服务。";
                if (rawErr) pl_tunnel_free_string(rawErr);
            }
        } else {
            errorText = err.localizedDescription ?: @"无法解析电脑伴随服务端口。";
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            self->_normalizedHost = normalized;
            self->_companionPort = port;
            self->_hostCert = hostCert;
            self->_clientCert = clientCert;
            self->_clientKey = clientKey;
            self->_currentPath = nil;
            self->_parentPath = nil;
            self->_entries = nil;
            self->_roots = roots;
            self->_loading = NO;
            self->_statusMessage = roots.count ? nil : (errorText ?: @"未发现可访问的电脑根目录。");
            [self.tableView reloadData];
        });
    });
}

- (void)loadDirectory:(NSString *)remotePath {
    if (!remotePath.length || !_companionPort) return;
    _loading = YES;
    _statusMessage = @"正在读取目录…";
    [self.tableView reloadData];

    NSString *host = _normalizedHost;
    uint16_t port = _companionPort;
    NSData *hostCert = _hostCert;
    NSData *clientCert = _clientCert;
    NSData *clientKey = _clientKey;

    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        char *rawErr = NULL;
        char *rawJson = pl_mobile_transfer_list(host.UTF8String, port,
            hostCert.bytes, hostCert.length, clientCert.bytes, clientCert.length,
            clientKey.bytes, clientKey.length, remotePath.UTF8String, &rawErr);
        NSString *resolvedPath = remotePath;
        NSString *parent = nil;
        NSArray<NSDictionary *> *entries = nil;
        NSString *errorText = nil;
        if (rawJson) {
            NSData *jsonData = rawJson != NULL ? [NSData dataWithBytes:rawJson length:strlen(rawJson)] : nil;
            pl_tunnel_free_string(rawJson);
            NSDictionary *obj = jsonData != nil
                ? [NSJSONSerialization JSONObjectWithData:jsonData options:0 error:nil]
                : nil;
            if ([obj isKindOfClass:NSDictionary.class] && [obj[@"entries"] isKindOfClass:NSArray.class]) {
                if ([obj[@"path"] isKindOfClass:NSString.class]) resolvedPath = obj[@"path"];
                if ([obj[@"parent"] isKindOfClass:NSString.class]) parent = obj[@"parent"];
                entries = obj[@"entries"];
            } else {
                errorText = @"无法解析目录列表。";
            }
        } else {
            errorText = rawErr ? [NSString stringWithUTF8String:rawErr] : @"读取目录失败。";
            if (rawErr) pl_tunnel_free_string(rawErr);
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            self->_loading = NO;
            if (entries) {
                self->_currentPath = resolvedPath;
                self->_parentPath = parent;
                self->_entries = entries;
                self->_statusMessage = entries.count ? nil : @"此文件夹为空";
            } else {
                [self showAlert:@"无法打开目录" message:errorText ?: @"读取失败"];
            }
            [self.tableView reloadData];
        });
    });
}

- (void)downloadRemoteFile:(NSDictionary *)entry {
    NSString *remotePath = entry[@"path"];
    NSString *rawName = entry[@"name"];
    NSString *fileName = PLSanitizedDownloadFileName(rawName.length ? rawName : @"download.bin");
    if (!remotePath.length || !_companionPort) return;
    if (!fileName) {
        [self showAlert:@"下载失败" message:@"无效的远端文件名。"];
        return;
    }

    NSArray<NSURL *> *docs = [NSFileManager.defaultManager URLsForDirectory:NSDocumentDirectory inDomains:NSUserDomainMask];
    NSURL *dir = [docs.firstObject URLByAppendingPathComponent:@"PiuLinkDownloads" isDirectory:YES];
    [NSFileManager.defaultManager createDirectoryAtURL:dir withIntermediateDirectories:YES attributes:nil error:nil];
    NSURL *destURL = [dir URLByAppendingPathComponent:fileName];
    NSString *dirPrefix = dir.URLByStandardizingPath.path;
    if (![dirPrefix hasSuffix:@"/"]) {
        dirPrefix = [dirPrefix stringByAppendingString:@"/"];
    }
    if (![destURL.URLByStandardizingPath.path hasPrefix:dirPrefix]) {
        [self showAlert:@"下载失败" message:@"目标路径越界，已拒绝下载。"];
        return;
    }

    PLTransferProgressState *state = [PLTransferProgressState new];
    state.progress = [NSProgress progressWithTotalUnitCount:0];
    UIAlertController *alert = [UIAlertController alertControllerWithTitle:[NSString stringWithFormat:@"正在下载 %@", fileName]
                                                                   message:@"正在连接电脑…"
                                                            preferredStyle:UIAlertControllerStyleAlert];
    state.alert = alert;
    [alert addAction:[UIAlertAction actionWithTitle:@"取消" style:UIAlertActionStyleCancel handler:^(__unused UIAlertAction *action) {
        [state.progress cancel];
    }]];
    [self presentViewController:alert animated:YES completion:nil];

    NSString *host = _normalizedHost;
    uint16_t port = _companionPort;
    NSData *hostCert = _hostCert;
    NSData *clientCert = _clientCert;
    NSData *clientKey = _clientKey;

    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        char *rawErr = NULL;
        int rc = pl_mobile_transfer_download(host.UTF8String, port,
            hostCert.bytes, hostCert.length, clientCert.bytes, clientCert.length,
            clientKey.bytes, clientKey.length, remotePath.UTF8String, destURL.fileSystemRepresentation,
            PLTransferActiveCallback, PLTransferProgressCallback, (__bridge void *)state, &rawErr);
        NSString *errText = rawErr ? [NSString stringWithUTF8String:rawErr] : nil;
        if (rawErr) pl_tunnel_free_string(rawErr);

        dispatch_async(dispatch_get_main_queue(), ^{
            void (^afterDismiss)(void) = ^{
                if (rc == 0) {
                    UIActivityViewController *share = [[UIActivityViewController alloc] initWithActivityItems:@[destURL] applicationActivities:nil];
                    share.popoverPresentationController.sourceView = self.view;
                    share.popoverPresentationController.sourceRect = CGRectMake(CGRectGetMidX(self.view.bounds), CGRectGetMidY(self.view.bounds), 1, 1);
                    [self presentViewController:share animated:YES completion:nil];
                } else if (!state.progress.isCancelled) {
                    [self showAlert:@"下载失败" message:errText ?: @"无法从电脑下载该文件。"];
                }
            };
            if (alert.presentingViewController) {
                [alert dismissViewControllerAnimated:YES completion:afterDismiss];
            } else {
                afterDismiss();
            }
        });
    });
}

#pragma mark - Upload

- (void)uploadTapped {
    UIDocumentPickerViewController *picker = [[UIDocumentPickerViewController alloc] initForOpeningContentTypes:@[UTTypeItem] asCopy:NO];
    picker.delegate = self;
    picker.allowsMultipleSelection = NO;
    [self presentViewController:picker animated:YES completion:nil];
}

- (void)documentPicker:(UIDocumentPickerViewController *)controller didPickDocumentsAtURLs:(NSArray<NSURL *> *)urls {
    NSURL *url = urls.firstObject;
    if (!url || !_companionPort) return;

    NSString *normalized = _normalizedHost;
    BOOL loopback = [normalized isEqualToString:@"127.0.0.1"] || [normalized isEqualToString:@"::1"] || [normalized isEqualToString:@"localhost"];
    uint16_t tunnelPort = (loopback && self.tunnelPortBlock) ? self.tunnelPortBlock(self.host.uuid) : 0;

    PLTransferProgressState *state = [PLTransferProgressState new];
    state.progress = [NSProgress progressWithTotalUnitCount:0];
    state.isUpload = YES;
    UIAlertController *alert = [UIAlertController alertControllerWithTitle:@"正在上传文件到电脑"
                                                                   message:url.lastPathComponent ?: @"准备发送…"
                                                            preferredStyle:UIAlertControllerStyleAlert];
    state.alert = alert;
    [alert addAction:[UIAlertAction actionWithTitle:@"取消" style:UIAlertActionStyleCancel handler:^(__unused UIAlertAction *action) {
        [state.progress cancel];
    }]];
    [self presentViewController:alert animated:YES completion:nil];

    uint16_t port = _companionPort;
    NSData *hostCert = _hostCert;
    NSData *clientCert = _clientCert;
    NSData *clientKey = _clientKey;
    NSString *deviceName = UIDevice.currentDevice.name;

    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        BOOL scoped = [url startAccessingSecurityScopedResource];
        __block int rc = -1;
        __block NSString *errText = nil;
        NSError *coordErr = nil;
        NSFileCoordinator *coordinator = [[NSFileCoordinator alloc] initWithFilePresenter:nil];
        @try {
            [coordinator coordinateReadingItemAtURL:url options:0 error:&coordErr byAccessor:^(NSURL *readableURL) {
                char *rawErr = NULL;
                rc = pl_mobile_send_file(normalized.UTF8String, port, tunnelPort,
                    hostCert.bytes, hostCert.length, clientCert.bytes, clientCert.length,
                    clientKey.bytes, clientKey.length, deviceName.UTF8String, readableURL.fileSystemRepresentation,
                    PLTransferActiveCallback, PLTransferProgressCallback, (__bridge void *)state, &rawErr);
                if (rawErr) {
                    errText = [NSString stringWithUTF8String:rawErr];
                    pl_tunnel_free_string(rawErr);
                }
            }];
        } @finally {
            if (scoped) [url stopAccessingSecurityScopedResource];
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            void (^afterDismiss)(void) = ^{
                if (rc == 0) {
                    [self showAlert:@"上传完成" message:@"电脑已确认保存该文件。"];
                } else if (rc == -2) {
                    [self showAlert:@"尚未确认保存" message:@"重试前请查看电脑的下载文件夹。"];
                } else if (!state.progress.isCancelled) {
                    [self showAlert:@"上传失败" message:errText ?: coordErr.localizedDescription ?: @"发送文件失败。"];
                }
            };
            if (alert.presentingViewController) {
                [alert dismissViewControllerAnimated:YES completion:afterDismiss];
            } else {
                afterDismiss();
            }
        });
    });
}

- (void)showAlert:(NSString *)title message:(NSString *)message {
    UIAlertController *a = [UIAlertController alertControllerWithTitle:title message:message preferredStyle:UIAlertControllerStyleAlert];
    [a addAction:[UIAlertAction actionWithTitle:@"确定" style:UIAlertActionStyleDefault handler:nil]];
    [self presentViewController:a animated:YES completion:nil];
}

#pragma mark - UITableViewDataSource

- (NSInteger)numberOfSectionsInTableView:(UITableView *)tableView {
    return _currentPath.length ? 2 : 1;
}

- (NSString *)tableView:(UITableView *)tableView titleForHeaderInSection:(NSInteger)section {
    if (!_currentPath.length) {
        return @"电脑目录（点按浏览并下载到本机）";
    }
    if (section == 0) return _currentPath;
    return [NSString stringWithFormat:@"文件列表（%lu 项）", (unsigned long)_entries.count];
}

- (NSInteger)tableView:(UITableView *)tableView numberOfRowsInSection:(NSInteger)section {
    if (_loading || (_statusMessage.length && !_currentPath.length && !_roots.count)) {
        return 1;
    }
    if (!_currentPath.length) {
        return (NSInteger)_roots.count;
    }
    if (section == 0) {
        return _parentPath.length ? 2 : 1;
    }
    return MAX(1, (NSInteger)_entries.count);
}

- (UITableViewCell *)tableView:(UITableView *)tableView cellForRowAtIndexPath:(NSIndexPath *)indexPath {
    UITableViewCell *cell = [tableView dequeueReusableCellWithIdentifier:@"ftCell"];
    if (!cell) {
        cell = [[UITableViewCell alloc] initWithStyle:UITableViewCellStyleSubtitle reuseIdentifier:@"ftCell"];
    }
    cell.accessoryType = UITableViewCellAccessoryNone;
    cell.selectionStyle = UITableViewCellSelectionStyleDefault;

    if (_loading || (!_currentPath.length && !_roots.count)) {
        cell.textLabel.text = _statusMessage ?: @"正在加载…";
        cell.detailTextLabel.text = nil;
        cell.imageView.image = [UIImage systemImageNamed:@"arrow.triangle.2.circlepath"];
        cell.selectionStyle = UITableViewCellSelectionStyleNone;
        return cell;
    }

    if (!_currentPath.length) {
        NSDictionary *root = _roots[indexPath.row];
        cell.textLabel.text = root[@"label"] ?: root[@"path"] ?: @"目录";
        cell.detailTextLabel.text = root[@"path"];
        NSString *kind = root[@"kind"];
        NSString *icon = [kind isEqualToString:@"drive"] ? @"externaldrive.fill" : @"folder.fill";
        cell.imageView.image = [UIImage systemImageNamed:icon];
        cell.accessoryType = UITableViewCellAccessoryDisclosureIndicator;
        return cell;
    }

    if (indexPath.section == 0) {
        if (indexPath.row == 0 && _parentPath.length) {
            cell.textLabel.text = @"返回上级目录";
            cell.detailTextLabel.text = _parentPath;
            cell.imageView.image = [UIImage systemImageNamed:@"arrow.turn.up.left"];
        } else {
            cell.textLabel.text = @"返回电脑根目录";
            cell.detailTextLabel.text = nil;
            cell.imageView.image = [UIImage systemImageNamed:@"desktopcomputer"];
        }
        return cell;
    }

    if (!_entries.count) {
        cell.textLabel.text = _statusMessage ?: @"此文件夹为空";
        cell.detailTextLabel.text = nil;
        cell.imageView.image = [UIImage systemImageNamed:@"tray"];
        cell.selectionStyle = UITableViewCellSelectionStyleNone;
        return cell;
    }

    NSDictionary *entry = _entries[indexPath.row];
    BOOL isDir = [entry[@"isDir"] boolValue];
    cell.textLabel.text = entry[@"name"] ?: @"";
    if (isDir) {
        cell.detailTextLabel.text = @"文件夹";
        cell.imageView.image = [UIImage systemImageNamed:@"folder.fill"];
        cell.accessoryType = UITableViewCellAccessoryDisclosureIndicator;
    } else {
        long long sz = [entry[@"size"] longLongValue];
        cell.detailTextLabel.text = [NSByteCountFormatter stringFromByteCount:sz countStyle:NSByteCountFormatterCountStyleFile];
        cell.imageView.image = [UIImage systemImageNamed:@"doc.fill"];
        cell.accessoryType = UITableViewCellAccessoryDetailButton;
    }
    return cell;
}

- (void)tableView:(UITableView *)tableView didSelectRowAtIndexPath:(NSIndexPath *)indexPath {
    [tableView deselectRowAtIndexPath:indexPath animated:YES];
    if (_loading) return;
    if (!_currentPath.length) {
        if (indexPath.row < (NSInteger)_roots.count) {
            NSString *path = _roots[indexPath.row][@"path"];
            if (path.length) [self loadDirectory:path];
        }
        return;
    }
    if (indexPath.section == 0) {
        if (indexPath.row == 0 && _parentPath.length) {
            [self loadDirectory:_parentPath];
        } else {
            _currentPath = nil;
            _parentPath = nil;
            _entries = nil;
            _statusMessage = nil;
            [self.tableView reloadData];
        }
        return;
    }
    if (indexPath.row < (NSInteger)_entries.count) {
        NSDictionary *entry = _entries[indexPath.row];
        if ([entry[@"isDir"] boolValue]) {
            [self loadDirectory:entry[@"path"]];
        } else {
            [self downloadRemoteFile:entry];
        }
    }
}

@end
