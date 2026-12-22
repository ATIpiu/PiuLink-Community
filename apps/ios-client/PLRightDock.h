#import <UIKit/UIKit.h>

NS_ASSUME_NONNULL_BEGIN

typedef NS_ENUM(NSInteger, PLRightDockItemType) {
    PLRightDockItemTypeFunction = 0,
    PLRightDockItemTypeShortcut = 1,
};

@interface PLRightDockItem : NSObject
@property (nonatomic, copy) NSString *itemId;
@property (nonatomic, assign) PLRightDockItemType type;
@property (nonatomic, copy) NSString *action;
@property (nonatomic, assign) NSInteger keyCode;   // Windows VK code
@property (nonatomic, assign) NSInteger modifiers; // 1=Shift, 2=Ctrl, 4=Alt, 8=Win
@property (nonatomic, copy) NSString *icon;        // SF Symbol name
@property (nonatomic, copy) NSString *label;

+ (instancetype)functionItem:(NSString *)action;
+ (instancetype)shortcutItem:(NSInteger)keyCode modifiers:(NSInteger)modifiers icon:(NSString *)icon label:(NSString *)label;
- (instancetype)copyItem;
- (NSString *)displayLabel;
- (NSString *)subtitle;
- (NSDictionary *)toDictionary;
+ (nullable instancetype)fromDictionary:(NSDictionary *)dict;
@end

@interface PLRightDockConfig : NSObject
+ (BOOL)isRightDockVisible;
+ (void)setRightDockVisible:(BOOL)visible;
+ (NSArray<PLRightDockItem *> *)defaultItems;
+ (NSArray<PLRightDockItem *> *)loadItems;
+ (void)saveItems:(NSArray<PLRightDockItem *> *)items;
+ (NSArray<NSDictionary<NSString *, NSString *> *> *)availableFunctions;
+ (NSArray<NSString *> *)availableIcons;
+ (NSArray<NSDictionary<NSString *, id> *> *)shortcutPresets;
+ (NSArray<NSDictionary<NSString *, id> *> *)availableKeys;
+ (NSString *)formatChordWithKeyCode:(NSInteger)keyCode modifiers:(NSInteger)modifiers;
@end

@interface PLRightDockView : UIView
@property (nonatomic, copy, nullable) void (^onAction)(PLRightDockItem *item);
@property (nonatomic, copy, nullable) void (^onEditRequested)(void);
- (void)reloadButtons;
- (void)setAction:(NSString *)action active:(BOOL)active;
@end

@interface PLRightDockEditorViewController : UITableViewController
@property (nonatomic, copy, nullable) void (^onSaved)(void);
@end

NS_ASSUME_NONNULL_END
