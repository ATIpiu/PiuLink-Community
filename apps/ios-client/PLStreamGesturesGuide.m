#import "PLStreamGesturesGuide.h"
#import "PLAndroidTheme.h"

@implementation PLStreamPanelNavigationController
- (void)viewDidDisappear:(BOOL)animated {
    [super viewDidDisappear:animated];
    if (!self.isBeingDismissed && self.presentingViewController) return;
    void (^completion)(void) = self.onPanelDismissed;
    self.onPanelDismissed = nil;
    if (completion) dispatch_async(dispatch_get_main_queue(), completion);
}
@end

@interface PLStreamGesturesGuideViewController ()
@property (nonatomic, strong) UISegmentedControl *modeControl;
@property (nonatomic, strong) UIStackView *cardsStack;
@end

@implementation PLStreamGesturesGuideViewController

+ (void)presentFrom:(UIViewController *)presenter absoluteTouch:(BOOL)absoluteTouch {
    if (!presenter || presenter.presentedViewController) return;
    PLStreamGesturesGuideViewController *vc = [[PLStreamGesturesGuideViewController alloc] init];
    vc.absoluteTouchMode = absoluteTouch;
    UINavigationController *nav = [[PLStreamPanelNavigationController alloc] initWithRootViewController:vc];
    nav.modalPresentationStyle = UIModalPresentationPageSheet;
    if (@available(iOS 15.0, *)) {
        UISheetPresentationController *sheet = nav.sheetPresentationController;
        sheet.detents = @[UISheetPresentationControllerDetent.mediumDetent, UISheetPresentationControllerDetent.largeDetent];
        sheet.prefersGrabberVisible = YES;
    }
    [presenter presentViewController:nav animated:YES completion:nil];
}

- (void)viewDidLoad {
    [super viewDidLoad];
    self.title = PLClientText(@"Touch Gestures", @"触控手势说明");
    self.view.backgroundColor = PLClientCanvas();
    self.view.tintColor = PLClientAccent();
    self.navigationItem.rightBarButtonItem = [[UIBarButtonItem alloc]
        initWithBarButtonSystemItem:UIBarButtonSystemItemDone target:self action:@selector(dismissSelf)];

    UIScrollView *scroll = [[UIScrollView alloc] init];
    scroll.translatesAutoresizingMaskIntoConstraints = NO;
    [self.view addSubview:scroll];

    UIStackView *root = [[UIStackView alloc] init];
    root.translatesAutoresizingMaskIntoConstraints = NO;
    root.axis = UILayoutConstraintAxisVertical;
    root.spacing = 14;
    [scroll addSubview:root];

    self.modeControl = [[UISegmentedControl alloc] initWithItems:@[
        PLClientText(@"Trackpad", @"触控板模式"),
        PLClientText(@"Direct Touch", @"直接触控")
    ]];
    self.modeControl.selectedSegmentIndex = self.absoluteTouchMode ? 1 : 0;
    self.modeControl.backgroundColor = PLClientControl();
    self.modeControl.selectedSegmentTintColor = PLClientPrimaryFill();
    [self.modeControl setTitleTextAttributes:@{NSForegroundColorAttributeName: PLClientPrimaryInk()}
                                    forState:UIControlStateSelected];
    [self.modeControl setTitleTextAttributes:@{NSForegroundColorAttributeName: PLClientMuted()}
                                    forState:UIControlStateNormal];
    [self.modeControl addTarget:self action:@selector(modeChanged:) forControlEvents:UIControlEventValueChanged];
    [self.modeControl.heightAnchor constraintEqualToConstant:38].active = YES;
    [root addArrangedSubview:self.modeControl];

    self.cardsStack = [[UIStackView alloc] init];
    self.cardsStack.axis = UILayoutConstraintAxisVertical;
    self.cardsStack.spacing = 12;
    [root addArrangedSubview:self.cardsStack];

    UILayoutGuide *safe = self.view.safeAreaLayoutGuide;
    [NSLayoutConstraint activateConstraints:@[
        [scroll.topAnchor constraintEqualToAnchor:safe.topAnchor],
        [scroll.bottomAnchor constraintEqualToAnchor:self.view.bottomAnchor],
        [scroll.leadingAnchor constraintEqualToAnchor:safe.leadingAnchor],
        [scroll.trailingAnchor constraintEqualToAnchor:safe.trailingAnchor],
        [root.topAnchor constraintEqualToAnchor:scroll.contentLayoutGuide.topAnchor constant:16],
        [root.bottomAnchor constraintEqualToAnchor:scroll.contentLayoutGuide.bottomAnchor constant:-24],
        [root.leadingAnchor constraintEqualToAnchor:scroll.frameLayoutGuide.leadingAnchor constant:16],
        [root.trailingAnchor constraintEqualToAnchor:scroll.frameLayoutGuide.trailingAnchor constant:-16],
    ]];

    [self rebuildCards];
}

- (void)traitCollectionDidChange:(UITraitCollection *)previousTraitCollection {
    [super traitCollectionDidChange:previousTraitCollection];
    if ([self.traitCollection hasDifferentColorAppearanceComparedToTraitCollection:previousTraitCollection]) {
        CGColorRef border = [PLClientBorder() resolvedColorWithTraitCollection:self.traitCollection].CGColor;
        for (UIView *card in self.cardsStack.arrangedSubviews) {
            card.layer.borderColor = border;
        }
    }
}

- (NSArray<UIKeyCommand *> *)keyCommands {
    return @[
        [UIKeyCommand keyCommandWithInput:UIKeyInputEscape modifierFlags:0 action:@selector(dismissSelf)],
    ];
}

- (void)dismissSelf {
    [self dismissViewControllerAnimated:YES completion:nil];
}

- (void)modeChanged:(UISegmentedControl *)sender {
    self.absoluteTouchMode = (sender.selectedSegmentIndex == 1);
    [self rebuildCards];
}

- (UIView *)cardWithSymbol:(NSString *)symbol title:(NSString *)title detail:(NSString *)detail badge:(NSString *)badge {
    UIView *card = [[UIView alloc] init];
    PLBentoSurface(card, PLClientSurface());

    UIView *iconWrap = [[UIView alloc] init];
    iconWrap.translatesAutoresizingMaskIntoConstraints = NO;
    iconWrap.backgroundColor = PLClientTint();
    iconWrap.layer.cornerRadius = 12;
    iconWrap.layer.cornerCurve = kCACornerCurveContinuous;

    UIImageSymbolConfiguration *symCfg = [UIImageSymbolConfiguration configurationWithPointSize:18 weight:UIImageSymbolWeightSemibold];
    UIImageView *icon = [[UIImageView alloc] initWithImage:[UIImage systemImageNamed:symbol withConfiguration:symCfg]];
    icon.translatesAutoresizingMaskIntoConstraints = NO;
    icon.tintColor = PLClientAccent();
    icon.contentMode = UIViewContentModeScaleAspectFit;
    [iconWrap addSubview:icon];

    UILabel *badgeLabel = [[UILabel alloc] init];
    badgeLabel.text = badge;
    badgeLabel.font = [UIFont systemFontOfSize:11 weight:UIFontWeightSemibold];
    badgeLabel.textColor = PLClientAccent();

    UILabel *titleLabel = [[UILabel alloc] init];
    titleLabel.text = title;
    titleLabel.font = [UIFont systemFontOfSize:15 weight:UIFontWeightSemibold];
    titleLabel.textColor = PLClientInk();
    titleLabel.numberOfLines = 0;

    UILabel *detailLabel = [[UILabel alloc] init];
    detailLabel.text = detail;
    detailLabel.font = [UIFont systemFontOfSize:13 weight:UIFontWeightRegular];
    detailLabel.textColor = PLClientMuted();
    detailLabel.numberOfLines = 0;

    UIStackView *textStack = [[UIStackView alloc] initWithArrangedSubviews:@[badgeLabel, titleLabel, detailLabel]];
    textStack.axis = UILayoutConstraintAxisVertical;
    textStack.spacing = 4;

    UIStackView *row = [[UIStackView alloc] initWithArrangedSubviews:@[iconWrap, textStack]];
    row.translatesAutoresizingMaskIntoConstraints = NO;
    row.axis = UILayoutConstraintAxisHorizontal;
    row.alignment = UIStackViewAlignmentTop;
    row.spacing = 12;
    [card addSubview:row];

    [NSLayoutConstraint activateConstraints:@[
        [iconWrap.widthAnchor constraintEqualToConstant:40],
        [iconWrap.heightAnchor constraintEqualToConstant:40],
        [icon.centerXAnchor constraintEqualToAnchor:iconWrap.centerXAnchor],
        [icon.centerYAnchor constraintEqualToAnchor:iconWrap.centerYAnchor],
        [row.topAnchor constraintEqualToAnchor:card.topAnchor constant:14],
        [row.bottomAnchor constraintEqualToAnchor:card.bottomAnchor constant:-14],
        [row.leadingAnchor constraintEqualToAnchor:card.leadingAnchor constant:14],
        [row.trailingAnchor constraintEqualToAnchor:card.trailingAnchor constant:-14],
    ]];
    return card;
}

- (void)rebuildCards {
    for (UIView *sub in self.cardsStack.arrangedSubviews.copy) {
        [self.cardsStack removeArrangedSubview:sub];
        [sub removeFromSuperview];
    }
    NSArray<NSDictionary<NSString *, NSString *> *> *cards;
    if (self.absoluteTouchMode) {
        cards = @[
            @{
                @"symbol": @"hand.tap.fill",
                @"badge": PLClientText(@"1 FINGER", @"单指操作"),
                @"title": PLClientText(@"Tap to Click · Long-Press for Right Click", @"轻点即左键 · 长按即右键"),
                @"detail": PLClientText(@"Tap anywhere on the remote desktop to click directly at that spot. Press and hold to open the context menu, or drag to select and move windows.",
                                        @"点击画面任意位置即可直接触发左键；原地长按触发右键菜单，按住拖动可框选或拖拽窗口。"),
            },
            @{
                @"symbol": @"arrow.up.and.down.and.arrow.left.and.right",
                @"badge": PLClientText(@"2 FINGERS", @"双指操作"),
                @"title": PLClientText(@"Two-Finger Scroll & Pinch to Zoom", @"双指滚动与捏合缩放"),
                @"detail": PLClientText(@"Slide two fingers vertically to scroll documents or web pages. Pinch with two fingers to zoom in on small UI elements and pan while zoomed.",
                                        @"双指上下滑动可滚动页面与列表；双指捏合可局部放大远端画面并自由平移查看细节。"),
            },
            @{
                @"symbol": @"keyboard",
                @"badge": PLClientText(@"3 FINGERS / EDGE", @"三指与边缘"),
                @"title": PLClientText(@"Three-Finger Tap Keyboard & Stream Menu", @"三指呼出键盘与左侧菜单"),
                @"detail": PLClientText(@"Tap with three fingers to toggle the on-screen keyboard. Tap the left edge handle — or swipe right from the left screen edge even when the handle is hidden — to open the stream menu.",
                                        @"三指轻点可快速唤出或收起系统键盘；点击左侧悬浮球打开串流菜单，即使隐藏左侧悬浮球也可从屏幕左边缘向右滑动随时唤醒菜单。"),
            },
        ];
    } else {
        cards = @[
            @{
                @"symbol": @"cursorarrow.motionlines",
                @"badge": PLClientText(@"1 FINGER", @"单指操作"),
                @"title": PLClientText(@"Move Cursor · Tap Left Click · Double-Tap Drag", @"滑动指针 · 轻点左键 · 双击拖拽"),
                @"detail": PLClientText(@"Drag one finger anywhere to move the remote cursor smoothly. Tap to left-click, or double-tap and hold on the second tap to drag windows or select text.",
                                        @"单指在屏幕上滑动即可相对移动鼠标指针；单指轻点为左键单击，双击第二下按住不放即可拖拽窗口或选区。"),
            },
            @{
                @"symbol": @"hand.point.up.left.fill",
                @"badge": PLClientText(@"2 FINGERS", @"双指操作"),
                @"title": PLClientText(@"Two-Finger Tap Right Click & Scroll", @"双指轻点右键 · 双指上下滚轮"),
                @"detail": PLClientText(@"Tap with two fingers for a right-click. Slide two fingers up or down to scroll smoothly, or pinch with two fingers to zoom the stream viewport.",
                                        @"双指同时轻点触发右键菜单；双指上下滑动模拟鼠标滚轮，双指捏合可缩放串流视口。"),
            },
            @{
                @"symbol": @"keyboard",
                @"badge": PLClientText(@"3 FINGERS / EDGE", @"三指与快捷栏"),
                @"title": PLClientText(@"Three-Finger Keyboard & Shortcut Bar", @"三指键盘与底部快捷栏"),
                @"detail": PLClientText(@"Tap with three fingers to toggle the keyboard. Adjust pointer speed in Input settings, and swipe right from the left screen edge anytime to reopen the stream menu even if the left handle is hidden.",
                                        @"三指轻点可随时切换键盘；在输入菜单中可调节指针速度，即使隐藏左侧悬浮球，也可从屏幕左边缘向右滑动随时唤出串流菜单。"),
            },
        ];
    }
    for (NSDictionary<NSString *, NSString *> *spec in cards) {
        [self.cardsStack addArrangedSubview:[self cardWithSymbol:spec[@"symbol"]
                                                           title:spec[@"title"]
                                                          detail:spec[@"detail"]
                                                           badge:spec[@"badge"]]];
    }
}

@end
