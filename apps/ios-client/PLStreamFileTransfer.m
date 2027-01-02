#import "PLStreamFileTransfer.h"
#import "PLStreamGesturesGuide.h"
#import "PLAndroidTheme.h"
#import "PLMobileBridge.h"
#import "TemporaryHost.h"
#import "StreamConfiguration.h"
#import "DataManager.h"
#import "Network/PiuLinkInvite.h"
#import "CryptoManager.h"
#import "Utils.h"

extern void PLPresentSendFile(UIViewController *owner, TemporaryHost *host, UIView *source,
    uint16_t (^tunnelPort)(NSString *hostID));

@interface PLStreamFileTransferViewController ()
@property (nonatomic, strong) TemporaryHost *host;
@property (nonatomic, copy, nullable) PLStreamFileTunnelPortBlock tunnelPortBlock;
@property (nonatomic, strong, nullable) PLRemoteFileBrowser *browser;
@property (nonatomic, copy) NSArray<PLRemoteFileRoot *> *roots;
@property (nonatomic, strong, nullable) PLRemoteDirectoryListing *currentListing;
@property (nonatomic, copy, nullable) NSString *statusMessage;
@property (nonatomic, assign) BOOL loading;
@end

@implementation PLStreamFileTransferViewController

+ (void)presentFrom:(UIViewController *)presenter
               host:(TemporaryHost *)host
     fileTunnelPort:(nullable PLStreamFileTunnelPortBlock)tunnelPort {
    if (!presenter || presenter.presentedViewController || !host) return;
    PLStreamFileTransferViewController *vc = [[PLStreamFileTransferViewController alloc] initWithStyle:UITableViewStyleInsetGrouped];
    vc.host = host;
    vc.tunnelPortBlock = tunnelPort;
    UINavigationController *nav = [[PLStreamPanelNavigationController alloc] initWithRootViewController:vc];
    nav.modalPresentationStyle = UIModalPresentationPageSheet;
    [presenter presentViewController:nav animated:YES completion:nil];
}

+ (void)presentFrom:(UIViewController *)presenter streamConfig:(StreamConfiguration *)config {
    if (!presenter || !config) return;
    DataManager *data = [[DataManager alloc] init];
    NSArray<TemporaryHost *> *hosts = [data getHosts];
    TemporaryHost *matched = nil;
    for (TemporaryHost *candidate in hosts) {
        if (config.serverCert.length > 0 && [candidate.serverCert isEqualToData:config.serverCert]) {
            matched = candidate;
            break;
        }
    }
    if (!matched) {
        matched = [[TemporaryHost alloc] init];
        matched.uuid = config.hostUUID.length ? config.hostUUID : (config.host ?: @"stream-host");
        matched.name = config.appName ?: @"Host";
        matched.activeAddress = config.host;
        matched.httpsPort = config.httpsPort;
        matched.serverCert = config.serverCert;
        matched.state = StateOnline;
        matched.pairState = PairStatePaired;
    } else {
        if (config.host.length) matched.activeAddress = config.host;
        if (config.httpsPort > 0) matched.httpsPort = config.httpsPort;
        matched.state = StateOnline;
    }
    [self presentFrom:presenter host:matched fileTunnelPort:^uint16_t(NSString *hostUUID) {
        return [PiuLinkInvite fileTransferPortForHost:hostUUID];
    }];
}

- (void)viewDidLoad {
    [super viewDidLoad];
    self.title = PLClientText(@"File Transfer", @"双向文件传输");
    self.view.tintColor = PLClientAccent();
    self.tableView.backgroundColor = PLClientCanvas();
    self.tableView.separatorColor = PLClientBorder();
    self.roots = @[];

    self.navigationItem.leftBarButtonItem = [[UIBarButtonItem alloc]
        initWithBarButtonSystemItem:UIBarButtonSystemItemClose target:self action:@selector(closeTapped)];
    self.navigationItem.rightBarButtonItem = [[UIBarButtonItem alloc]
        initWithTitle:PLClientText(@"Upload", @"上传文件") style:UIBarButtonItemStyleDone
               target:self action:@selector(uploadTapped)];

    [self connectAndLoadRoots];
}

- (void)closeTapped {
    [self dismissViewControllerAnimated:YES completion:nil];
}

- (void)uploadTapped {
    if (!self.host) return;
    PLPresentSendFile(self, self.host, self.view, self.tunnelPortBlock);
}

- (void)connectAndLoadRoots {
    self.loading = YES;
    self.statusMessage = PLClientText(@"Connecting to paired computer…", @"正在连接主机文件服务…");
    [self.tableView reloadData];

    TemporaryHost *host = self.host;
    NSString *route = host.activeAddress ?: host.localAddress ?: host.address;
    NSString *address = [Utils addressPortStringToAddress:route];
    NSString *hostID = host.uuid;
    NSData *serverCert = host.serverCert;
    uint16_t httpsPort = host.httpsPort;

    __weak typeof(self) weakSelf = self;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        NSError *error = nil;
        NSData *cert = [CryptoManager readCertFromFile];
        NSData *key = [CryptoManager readKeyFromFile];
        NSString *pin = serverCert.length ? MobileCertificatePin(serverCert, &error) : nil;
        uint16_t companionPort = pin.length ? PLResolveCompanionPort(address, httpsPort, hostID, pin, cert, key, &error) : 0;
        PLRemoteFileBrowser *browser = nil;
        NSArray<PLRemoteFileRoot *> *roots = nil;
        if (companionPort > 0 && pin.length) {
            browser = [[PLRemoteFileBrowser alloc] initWithAddress:address port:companionPort pin:pin certificate:cert key:key];
            roots = [browser listRoots:&error];
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            PLStreamFileTransferViewController *owner = weakSelf;
            if (!owner) return;
            owner.loading = NO;
            owner.browser = browser;
            owner.currentListing = nil;
            if (roots) {
                owner.roots = roots;
                owner.statusMessage = roots.count == 0 ? PLClientText(@"No remote directories available.", @"没有可浏览的远端目录。") : nil;
            } else {
                owner.roots = @[];
                owner.statusMessage = error.localizedDescription ?: PLClientText(@"Could not load remote folders.", @"无法读取主机目录列表。");
            }
            [owner.tableView reloadData];
        });
    });
}

- (void)loadDirectory:(NSString *)remotePath {
    if (!self.browser || !remotePath.length) return;
    self.loading = YES;
    self.statusMessage = PLClientText(@"Loading folder…", @"正在加载目录…");
    [self.tableView reloadData];

    PLRemoteFileBrowser *browser = self.browser;
    __weak typeof(self) weakSelf = self;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        NSError *error = nil;
        PLRemoteDirectoryListing *listing = [browser listDirectory:remotePath error:&error];
        dispatch_async(dispatch_get_main_queue(), ^{
            PLStreamFileTransferViewController *owner = weakSelf;
            if (!owner) return;
            owner.loading = NO;
            if (listing) {
                owner.currentListing = listing;
                owner.statusMessage = listing.entries.count == 0 ? PLClientText(@"Folder is empty.", @"当前目录为空。") : nil;
            } else {
                owner.statusMessage = error.localizedDescription ?: PLClientText(@"Could not open folder.", @"无法打开该目录。");
            }
            [owner.tableView reloadData];
        });
    });
}

static UIViewController *PLTopPresenter(UIViewController *root) {
    UIViewController *top = root;
    while (top.presentedViewController && !top.presentedViewController.isBeingDismissed) {
        top = top.presentedViewController;
    }
    return top;
}

static NSString *PLSanitizedDownloadFileName(NSString *rawName) {
    if (![rawName isKindOfClass:NSString.class]) return nil;
    NSString *base = rawName.lastPathComponent ?: @"";
    NSCharacterSet *forbidden = [NSCharacterSet characterSetWithCharactersInString:@"/\\:*?\"<>|"];
    NSMutableString *clean = [NSMutableString stringWithCapacity:base.length];
    NSCharacterSet *controlChars = NSCharacterSet.controlCharacterSet;
    for (NSUInteger i = 0; i < base.length; i++) {
        unichar ch = [base characterAtIndex:i];
        if ([controlChars characterIsMember:ch]) continue;
        if ([forbidden characterIsMember:ch]) {
            [clean appendString:@"_"];
        } else {
            [clean appendFormat:@"%C", ch];
        }
    }
    NSString *trimmed = [clean stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
    if (!trimmed.length || [trimmed isEqualToString:@"."] || [trimmed isEqualToString:@".."]) {
        return nil;
    }
    if (trimmed.length > 240) {
        NSString *ext = trimmed.pathExtension;
        if (ext.length > 0 && ext.length <= 24) {
            NSString *stem = [trimmed.stringByDeletingPathExtension substringToIndex:MIN(trimmed.stringByDeletingPathExtension.length, (NSUInteger)(239 - ext.length))];
            trimmed = [NSString stringWithFormat:@"%@.%@", stem, ext];
        } else {
            trimmed = [trimmed substringToIndex:240];
        }
    }
    return trimmed;
}

- (nullable NSURL *)uniqueDownloadURLForFileName:(NSString *)fileName {
    NSString *clean = PLSanitizedDownloadFileName(fileName.length ? fileName : @"download.bin");
    if (!clean) return nil;
    NSURL *docs = [NSFileManager.defaultManager URLsForDirectory:NSDocumentDirectory inDomains:NSUserDomainMask].firstObject;
    NSURL *dir = [docs URLByAppendingPathComponent:@"PiuLink Downloads" isDirectory:YES];
    [NSFileManager.defaultManager createDirectoryAtURL:dir withIntermediateDirectories:YES attributes:nil error:nil];
    NSString *dirPrefix = dir.URLByStandardizingPath.path;
    if (![dirPrefix hasSuffix:@"/"]) {
        dirPrefix = [dirPrefix stringByAppendingString:@"/"];
    }
    NSURL *candidate = [dir URLByAppendingPathComponent:clean];
    if (![candidate.URLByStandardizingPath.path hasPrefix:dirPrefix]) return nil;
    NSString *stem = clean.stringByDeletingPathExtension;
    NSString *ext = clean.pathExtension;
    NSInteger suffix = 1;
    while ([NSFileManager.defaultManager fileExistsAtPath:candidate.path]) {
        NSString *alt = ext.length > 0
            ? [NSString stringWithFormat:@"%@ (%ld).%@", stem, (long)suffix, ext]
            : [NSString stringWithFormat:@"%@ (%ld)", stem, (long)suffix];
        candidate = [dir URLByAppendingPathComponent:alt];
        if (![candidate.URLByStandardizingPath.path hasPrefix:dirPrefix]) return nil;
        suffix++;
    }
    return candidate;
}

- (void)downloadEntry:(PLRemoteFileEntry *)entry fromRect:(CGRect)rect {
    if (!self.browser || entry.isDirectory || self.presentedViewController) return;
    NSURL *destURL = [self uniqueDownloadURLForFileName:entry.name];
    if (!destURL) {
        UIAlertController *errAlert = [UIAlertController alertControllerWithTitle:PLClientText(@"Download Failed", @"下载失败")
            message:PLClientText(@"Invalid remote file name.", @"无效的远端文件名。")
            preferredStyle:UIAlertControllerStyleAlert];
        [errAlert addAction:[UIAlertAction actionWithTitle:PLClientText(@"OK", @"确定") style:UIAlertActionStyleCancel handler:nil]];
        [PLTopPresenter(self) presentViewController:errAlert animated:YES completion:nil];
        return;
    }
    NSProgress *progress = [NSProgress progressWithTotalUnitCount:(int64_t)entry.size];
    UIAlertController *alert = [UIAlertController alertControllerWithTitle:PLClientText(@"Downloading", @"正在下载文件")
        message:entry.name preferredStyle:UIAlertControllerStyleAlert];
    [alert addAction:[UIAlertAction actionWithTitle:PLClientText(@"Cancel", @"取消")
                                              style:UIAlertActionStyleCancel
                                            handler:^(UIAlertAction *a) { [progress cancel]; }]];
    PLRemoteFileBrowser *browser = self.browser;
    __weak typeof(self) weakSelf = self;
    // A cached file or an immediate server rejection can finish before
    // presentation. Wait for UIKit to complete the transition before starting.
    [self presentViewController:alert animated:YES completion:^{
        if (!weakSelf || progress.isCancelled) return;
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
            NSError *error = nil;
            BOOL ok = [browser downloadRemoteFile:entry.path
                                           toPath:destURL.path
                                         progress:progress
                                         onUpdate:^(uint64_t received, uint64_t total) {
                dispatch_async(dispatch_get_main_queue(), ^{
                    if (progress.isCancelled || !alert.presentingViewController) return;
                    NSString *got = [NSByteCountFormatter stringFromByteCount:(long long)received countStyle:NSByteCountFormatterCountStyleFile];
                    NSString *all = [NSByteCountFormatter stringFromByteCount:(long long)total countStyle:NSByteCountFormatterCountStyleFile];
                    alert.message = [NSString stringWithFormat:@"%@\n%@ / %@", entry.name, got, all];
                });
            } error:&error];
            dispatch_async(dispatch_get_main_queue(), ^{
                PLStreamFileTransferViewController *owner = weakSelf;
                if (!owner || progress.isCancelled || alert.isBeingDismissed) return;
                void (^finish)(void) = ^{
                    if (!owner.viewIfLoaded.window || progress.isCancelled) return;
                    if (ok) {
                        UIAlertController *done = [UIAlertController alertControllerWithTitle:PLClientText(@"Download Complete", @"下载完成")
                            message:[NSString stringWithFormat:PLClientText(@"Saved to Files → PiuLink Downloads/%@", @"已保存至「文件」→ PiuLink Downloads/%@"), destURL.lastPathComponent]
                            preferredStyle:UIAlertControllerStyleAlert];
                        [done addAction:[UIAlertAction actionWithTitle:PLClientText(@"Share / Open", @"分享 / 打开") style:UIAlertActionStyleDefault handler:^(UIAlertAction *a) {
                            UIActivityViewController *share = [[UIActivityViewController alloc] initWithActivityItems:@[destURL] applicationActivities:nil];
                            share.popoverPresentationController.sourceView = owner.tableView;
                            share.popoverPresentationController.sourceRect = rect;
                            [PLTopPresenter(owner) presentViewController:share animated:YES completion:nil];
                        }]];
                        [done addAction:[UIAlertAction actionWithTitle:PLClientText(@"Done", @"完成") style:UIAlertActionStyleCancel handler:nil]];
                        [PLTopPresenter(owner) presentViewController:done animated:YES completion:nil];
                    } else if (!progress.isCancelled) {
                        UIAlertController *errAlert = [UIAlertController alertControllerWithTitle:PLClientText(@"Download Failed", @"下载失败")
                            message:error.localizedDescription ?: PLClientText(@"Could not download file.", @"无法下载该文件。")
                            preferredStyle:UIAlertControllerStyleAlert];
                        [errAlert addAction:[UIAlertAction actionWithTitle:PLClientText(@"OK", @"确定") style:UIAlertActionStyleCancel handler:nil]];
                        [PLTopPresenter(owner) presentViewController:errAlert animated:YES completion:nil];
                    }
                };
                if (alert.presentingViewController) {
                    [alert dismissViewControllerAnimated:YES completion:finish];
                } else {
                    finish();
                }
            });
        });
    }];
}

#pragma mark - Table View

- (NSInteger)numberOfSectionsInTableView:(UITableView *)tableView {
    return 2;
}

- (NSString *)tableView:(UITableView *)tableView titleForHeaderInSection:(NSInteger)section {
    if (section == 0) {
        return PLClientText(@"Send to Computer", @"上传到电脑");
    }
    if (self.currentListing) {
        return self.currentListing.path;
    }
    return PLClientText(@"Browse Computer Files (Download)", @"浏览并下载电脑文件");
}

- (NSInteger)tableView:(UITableView *)tableView numberOfRowsInSection:(NSInteger)section {
    if (section == 0) return 1;
    NSInteger parentRows = self.currentListing ? 1 : 0;
    if (self.loading) return parentRows + 1;
    NSInteger rows = self.currentListing ? self.currentListing.entries.count : self.roots.count;
    return parentRows + rows + (self.statusMessage.length ? 1 : 0);
}

- (UITableViewCell *)tableView:(UITableView *)tableView cellForRowAtIndexPath:(NSIndexPath *)indexPath {
    UITableViewCell *cell = [tableView dequeueReusableCellWithIdentifier:@"ftCell"];
    if (!cell) cell = [[UITableViewCell alloc] initWithStyle:UITableViewCellStyleSubtitle reuseIdentifier:@"ftCell"];
    cell.backgroundColor = PLClientSurface();
    cell.textLabel.textColor = PLClientInk();
    cell.detailTextLabel.textColor = PLClientMuted();
    cell.imageView.tintColor = PLClientAccent();
    cell.accessoryType = UITableViewCellAccessoryNone;
    cell.detailTextLabel.text = nil;
    cell.imageView.image = nil;

    if (indexPath.section == 0) {
        cell.textLabel.text = PLClientText(@"Choose File to Upload…", @"选择手机文件发送到电脑…");
        cell.detailTextLabel.text = PLClientText(@"Saved to the computer's PiuLink inbox", @"发送至电脑端的 PiuLink 接收目录");
        cell.imageView.image = [UIImage systemImageNamed:@"arrow.up.doc.fill"];
        cell.accessoryType = UITableViewCellAccessoryDisclosureIndicator;
        return cell;
    }

    NSInteger itemIndex = indexPath.row - (self.currentListing ? 1 : 0);
    if (self.loading || self.statusMessage.length) {
        if (itemIndex == 0) {
            cell.textLabel.text = self.statusMessage ?: PLClientText(@"Loading…", @"加载中…");
            cell.textLabel.textColor = PLClientMuted();
            cell.textLabel.numberOfLines = 0;
            return cell;
        }
        itemIndex--;
    }
    cell.textLabel.numberOfLines = 1;
    if (self.currentListing) {
        if (indexPath.row == 0) {
            cell.textLabel.text = self.currentListing.parent.length
                ? PLClientText(@".. (Up one folder)", @"..（返回上一级）")
                : PLClientText(@"← All Computer Folders", @"← 返回根目录列表");
            cell.imageView.image = [UIImage systemImageNamed:@"arrow.uturn.up"];
            return cell;
        }
        PLRemoteFileEntry *entry = self.currentListing.entries[(NSUInteger)itemIndex];
        cell.textLabel.text = entry.name;
        if (entry.isDirectory) {
            cell.imageView.image = [UIImage systemImageNamed:@"folder.fill"];
            cell.detailTextLabel.text = PLClientText(@"Folder", @"文件夹");
            cell.accessoryType = UITableViewCellAccessoryDisclosureIndicator;
        } else {
            cell.detailTextLabel.text = [NSByteCountFormatter stringFromByteCount:(long long)entry.size countStyle:NSByteCountFormatterCountStyleFile];
            cell.imageView.image = [UIImage systemImageNamed:@"arrow.down.doc.fill"];
        }
        return cell;
    }

    PLRemoteFileRoot *root = self.roots[(NSUInteger)itemIndex];
    cell.textLabel.text = root.label;
    cell.detailTextLabel.text = root.path;
    cell.imageView.image = [UIImage systemImageNamed:[root.kind isEqualToString:@"drive"] ? @"externaldrive.fill" : @"folder.fill"];
    cell.accessoryType = UITableViewCellAccessoryDisclosureIndicator;
    return cell;
}

- (void)tableView:(UITableView *)tableView didSelectRowAtIndexPath:(NSIndexPath *)indexPath {
    [tableView deselectRowAtIndexPath:indexPath animated:YES];
    if (indexPath.section == 0) {
        [self uploadTapped];
        return;
    }
    if (self.loading) return;
    NSInteger itemIndex = indexPath.row - (self.currentListing ? 1 : 0) - (self.statusMessage.length ? 1 : 0);
    if (self.currentListing) {
        if (indexPath.row == 0) {
            if (self.currentListing.parent.length) {
                [self loadDirectory:self.currentListing.parent];
            } else {
                self.currentListing = nil;
                self.statusMessage = nil;
                [tableView reloadData];
            }
            return;
        }
        if (itemIndex < 0 || itemIndex >= (NSInteger)self.currentListing.entries.count) return;
        PLRemoteFileEntry *entry = self.currentListing.entries[(NSUInteger)itemIndex];
        if (entry.isDirectory) {
            [self loadDirectory:entry.path];
        } else {
            [self downloadEntry:entry fromRect:[tableView rectForRowAtIndexPath:indexPath]];
        }
        return;
    }
    if (itemIndex >= 0 && itemIndex < (NSInteger)self.roots.count) {
        [self loadDirectory:self.roots[(NSUInteger)itemIndex].path];
    }
}

@end
