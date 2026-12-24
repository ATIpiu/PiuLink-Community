#import "PLGesturesGuide.h"

@implementation PLGesturesGuideViewController {
    NSArray<NSDictionary *> *_sections;
}

+ (void)presentFrom:(UIViewController *)presenter {
    if (!presenter) return;
    UIViewController *vc = presenter;
    while (vc.presentedViewController && !vc.presentedViewController.isBeingDismissed) {
        vc = vc.presentedViewController;
    }
    PLGesturesGuideViewController *guide = [[PLGesturesGuideViewController alloc] initWithStyle:UITableViewStyleInsetGrouped];
    UINavigationController *nav = [[UINavigationController alloc] initWithRootViewController:guide];
    nav.modalPresentationStyle = UIModalPresentationFormSheet;
    [vc presentViewController:nav animated:YES completion:nil];
}

- (void)viewDidLoad {
    [super viewDidLoad];
    self.title = @"触控手势说明";
    self.navigationItem.rightBarButtonItem = [[UIBarButtonItem alloc] initWithTitle:@"完成"
                                                                              style:UIBarButtonItemStyleDone
                                                                             target:self
                                                                             action:@selector(closeTapped)];
    _sections = @[
        @{
            @"title": @"触控板模式（推荐）",
            @"rows": @[
                @{@"icon": @"hand.point.up.left", @"title": @"单指拖动", @"detail": @"相对移动远程鼠标光标"},
                @{@"icon": @"hand.tap", @"title": @"单指轻点", @"detail": @"模拟鼠标左键单击；双击并按住可拖拽窗口"},
                @{@"icon": @"hand.point.up.braille", @"title": @"双指轻点", @"detail": @"模拟鼠标右键点击"},
                @{@"icon": @"arrow.up.and.down", @"title": @"双指上下滑动", @"detail": @"触发远程页面滚轮上下滚动"},
                @{@"icon": @"arrow.up.left.and.arrow.down.right", @"title": @"双指捏合 / 展开", @"detail": @"放大或缩小远程桌面局部细节"},
                @{@"icon": @"hand.draw", @"title": @"缩放后三指拖动", @"detail": @"画面放大时平移视口，不会误触发系统键盘"},
                @{@"icon": @"keyboard", @"title": @"三指轻点", @"detail": @"快速弹出或收起系统键盘"},
            ],
        },
        @{
            @"title": @"直接触控模式",
            @"rows": @[
                @{@"icon": @"hand.tap.fill", @"title": @"单指轻点 / 拖动", @"detail": @"指哪点哪，直接映射到远程屏幕对应坐标"},
                @{@"icon": @"hand.tap", @"title": @"单指长按", @"detail": @"在目标位置触发鼠标右键菜单"},
                @{@"icon": @"arrow.up.and.down.circle", @"title": @"未缩放时双指滑动", @"detail": @"直接上下滚动远程窗口内容"},
            ],
        },
        @{
            @"title": @"快捷栏、自定义按键与游戏操控",
            @"rows": @[
                @{@"icon": @"rectangle.bottomthird.inset.filled", @"title": @"底部可折叠快捷栏", @"detail": @"点 ⌄ 收起、拖 ↕ 调整高度；Ctrl/Alt/Shift/Win 支持粘滞组合，长按自定义键可删除"},
                @{@"icon": @"square.grid.2x2", @"title": @"自定义屏幕按键", @"detail": @"在输入菜单开启编辑后自由摆放按键并调节大小与透明度，支持与视角滑动同时多点触控"},
                @{@"icon": @"gamecontroller", @"title": @"虚拟手柄与 WASD", @"detail": @"支持在输入菜单编辑虚拟手柄位置/缩放/透明度，自动适配安全区与横竖屏"},
                @{@"icon": @"slider.horizontal.3", @"title": @"悬浮球与画面设置", @"detail": @"支持闲置自动半透明、隐藏左右悬浮按钮（隐藏左侧球后可从屏幕左边缘右滑唤出菜单）、自由切换横屏/竖屏/自动旋转"},
            ],
        },
    ];
}

- (NSArray<UIKeyCommand *> *)keyCommands {
    return @[
        [UIKeyCommand keyCommandWithInput:UIKeyInputEscape modifierFlags:0 action:@selector(closeTapped)],
    ];
}

- (void)closeTapped {
    [self dismissViewControllerAnimated:YES completion:nil];
}

- (NSInteger)numberOfSectionsInTableView:(UITableView *)tableView {
    return (NSInteger)_sections.count;
}

- (NSString *)tableView:(UITableView *)tableView titleForHeaderInSection:(NSInteger)section {
    return _sections[section][@"title"];
}

- (NSInteger)tableView:(UITableView *)tableView numberOfRowsInSection:(NSInteger)section {
    return [(NSArray *)_sections[section][@"rows"] count];
}

- (UITableViewCell *)tableView:(UITableView *)tableView cellForRowAtIndexPath:(NSIndexPath *)indexPath {
    UITableViewCell *cell = [tableView dequeueReusableCellWithIdentifier:@"guideCell"];
    if (!cell) {
        cell = [[UITableViewCell alloc] initWithStyle:UITableViewCellStyleSubtitle reuseIdentifier:@"guideCell"];
        cell.selectionStyle = UITableViewCellSelectionStyleNone;
        cell.textLabel.font = [UIFont systemFontOfSize:15 weight:UIFontWeightSemibold];
        cell.detailTextLabel.font = [UIFont systemFontOfSize:13];
        cell.detailTextLabel.textColor = UIColor.secondaryLabelColor;
        cell.detailTextLabel.numberOfLines = 0;
    }
    NSDictionary *row = _sections[indexPath.section][@"rows"][indexPath.row];
    cell.textLabel.text = row[@"title"];
    cell.detailTextLabel.text = row[@"detail"];
    cell.imageView.image = [UIImage systemImageNamed:row[@"icon"]];
    return cell;
}

@end
