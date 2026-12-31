// Native macOS AppKit (NSStatusBar menü çubuğu) ve MediaPlayer (medya tuşları + Şimdi Çalıyor) köprüsü.

#import <AppKit/AppKit.h>
#import <AVFoundation/AVFoundation.h>
#import <CoreMedia/CoreMedia.h>
#import <Foundation/Foundation.h>
#import <IOSurface/IOSurfaceObjC.h>
#import <MediaPlayer/MediaPlayer.h>
#import <QuartzCore/QuartzCore.h>
#import <Security/Security.h>
#include <math.h>
#include <stdint.h>
#include <string.h>

typedef void (*TiniMediaCallback)(uint32_t button, void *user_data);
typedef void (*TiniTrayCallback)(uint32_t action, void *user_data);

// Button enum: 0=Play, 1=Pause, 2=Next, 3=Previous
static TiniMediaCallback g_media_cb = NULL;
static void *g_media_ud = NULL;
static id g_play_tok = nil;
static id g_pause_tok = nil;
static id g_toggle_tok = nil;
static id g_next_tok = nil;
static id g_prev_tok = nil;
static BOOL g_is_playing = NO;

void tini_macos_media_init(TiniMediaCallback cb, void *user_data) {
    dispatch_async(dispatch_get_main_queue(), ^{
        g_media_cb = cb;
        g_media_ud = user_data;
        MPRemoteCommandCenter *cc = [MPRemoteCommandCenter sharedCommandCenter];

        cc.playCommand.enabled = YES;
        g_play_tok = [cc.playCommand addTargetWithHandler:^MPRemoteCommandHandlerStatus(MPRemoteCommandEvent * _Nonnull event) {
            (void)event;
            if (g_media_cb) g_media_cb(0, g_media_ud);
            return MPRemoteCommandHandlerStatusSuccess;
        }];

        cc.pauseCommand.enabled = YES;
        g_pause_tok = [cc.pauseCommand addTargetWithHandler:^MPRemoteCommandHandlerStatus(MPRemoteCommandEvent * _Nonnull event) {
            (void)event;
            if (g_media_cb) g_media_cb(1, g_media_ud);
            return MPRemoteCommandHandlerStatusSuccess;
        }];

        cc.togglePlayPauseCommand.enabled = YES;
        g_toggle_tok = [cc.togglePlayPauseCommand addTargetWithHandler:^MPRemoteCommandHandlerStatus(MPRemoteCommandEvent * _Nonnull event) {
            (void)event;
            if (g_media_cb) g_media_cb(g_is_playing ? 1 : 0, g_media_ud);
            return MPRemoteCommandHandlerStatusSuccess;
        }];

        cc.nextTrackCommand.enabled = YES;
        g_next_tok = [cc.nextTrackCommand addTargetWithHandler:^MPRemoteCommandHandlerStatus(MPRemoteCommandEvent * _Nonnull event) {
            (void)event;
            if (g_media_cb) g_media_cb(2, g_media_ud);
            return MPRemoteCommandHandlerStatusSuccess;
        }];

        cc.previousTrackCommand.enabled = YES;
        g_prev_tok = [cc.previousTrackCommand addTargetWithHandler:^MPRemoteCommandHandlerStatus(MPRemoteCommandEvent * _Nonnull event) {
            (void)event;
            if (g_media_cb) g_media_cb(3, g_media_ud);
            return MPRemoteCommandHandlerStatusSuccess;
        }];
    });
}

void tini_macos_media_show(const char *title, const char *artist, const char *album) {
    NSString *nsTitle = title ? [NSString stringWithUTF8String:title] : @"";
    NSString *nsArtist = artist ? [NSString stringWithUTF8String:artist] : @"";
    NSString *nsAlbum = album ? [NSString stringWithUTF8String:album] : @"";
    dispatch_async(dispatch_get_main_queue(), ^{
        MPNowPlayingInfoCenter *center = [MPNowPlayingInfoCenter defaultCenter];
        NSMutableDictionary *info = [NSMutableDictionary dictionary];
        if (nsTitle.length > 0) info[MPMediaItemPropertyTitle] = nsTitle;
        if (nsArtist.length > 0) info[MPMediaItemPropertyArtist] = nsArtist;
        if (nsAlbum.length > 0) info[MPMediaItemPropertyAlbumTitle] = nsAlbum;
        info[MPNowPlayingInfoPropertyPlaybackRate] = g_is_playing ? @1.0 : @0.0;
        center.nowPlayingInfo = info;
    });
}

// playing: 1=Playing, 0=Paused, -1=Stopped
void tini_macos_media_set_playing(int32_t playing) {
    dispatch_async(dispatch_get_main_queue(), ^{
        MPNowPlayingInfoCenter *center = [MPNowPlayingInfoCenter defaultCenter];
        if (playing < 0) {
            g_is_playing = NO;
            center.playbackState = MPNowPlayingPlaybackStateStopped;
            center.nowPlayingInfo = nil;
            return;
        }
        g_is_playing = (playing != 0);
        center.playbackState = g_is_playing ? MPNowPlayingPlaybackStatePlaying : MPNowPlayingPlaybackStatePaused;
        NSMutableDictionary *info = center.nowPlayingInfo ? [center.nowPlayingInfo mutableCopy] : [NSMutableDictionary dictionary];
        info[MPNowPlayingInfoPropertyPlaybackRate] = g_is_playing ? @1.0 : @0.0;
        center.nowPlayingInfo = info;
    });
}

void tini_macos_media_shutdown(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        MPRemoteCommandCenter *cc = [MPRemoteCommandCenter sharedCommandCenter];
        if (g_play_tok) [cc.playCommand removeTarget:g_play_tok];
        if (g_pause_tok) [cc.pauseCommand removeTarget:g_pause_tok];
        if (g_toggle_tok) [cc.togglePlayPauseCommand removeTarget:g_toggle_tok];
        if (g_next_tok) [cc.nextTrackCommand removeTarget:g_next_tok];
        if (g_prev_tok) [cc.previousTrackCommand removeTarget:g_prev_tok];
        g_play_tok = g_pause_tok = g_toggle_tok = g_next_tok = g_prev_tok = nil;
        g_media_cb = NULL;
        g_media_ud = NULL;
        [MPNowPlayingInfoCenter defaultCenter].nowPlayingInfo = nil;
    });
}

// ---------------- Menu Bar Tray (NSStatusBar) ----------------
// Action enum: 0=Open, 1=Toggle, 2=Next, 3=Previous, 4=Quit

@interface TiniTrayController : NSObject
@property (nonatomic, strong) NSStatusItem *statusItem;
@property (nonatomic, strong) NSMenuItem *songItem;
@property (nonatomic, strong) NSMenuItem *toggleItem;
@property (nonatomic, strong) NSMenuItem *nextItem;
@property (nonatomic, strong) NSMenuItem *prevItem;
@property (nonatomic, assign) TiniTrayCallback callback;
@property (nonatomic, assign) void *userData;
@property (nonatomic, strong) NSImage *iconImage;
@end

@implementation TiniTrayController

- (void)onOpen:(id)sender {
    (void)sender;
    [[NSApplication sharedApplication] activateIgnoringOtherApps:YES];
    if (self.callback) self.callback(0, self.userData);
}

// Dock simgesine tıklandı ya da uygulama açıkken yeniden açıldı. winit bunu dinlemiyor;
// pencere kapatılıp saklanmışsa başka türlü geri gelmiyor.
- (void)onReopen:(NSAppleEventDescriptor *)event withReply:(NSAppleEventDescriptor *)reply {
    (void)event;
    (void)reply;
    [self onOpen:nil];
}

- (void)onToggle:(id)sender {
    (void)sender;
    if (self.callback) self.callback(1, self.userData);
}

- (void)onNext:(id)sender {
    (void)sender;
    if (self.callback) self.callback(2, self.userData);
}

- (void)onPrev:(id)sender {
    (void)sender;
    if (self.callback) self.callback(3, self.userData);
}

- (void)onQuit:(id)sender {
    (void)sender;
    if (self.callback) self.callback(4, self.userData);
}

- (void)ensureStatusItem {
    if (self.statusItem != nil) return;
    NSStatusItem *item = [[NSStatusBar systemStatusBar] statusItemWithLength:NSSquareStatusItemLength];
    if (self.iconImage) {
        item.button.image = self.iconImage;
    } else {
        item.button.title = @"♪";
    }
    item.button.toolTip = @"Tını";

    NSMenu *menu = [[NSMenu alloc] initWithTitle:@"Tını"];
    self.songItem = [[NSMenuItem alloc] initWithTitle:@"Tını" action:nil keyEquivalent:@""];
    self.songItem.enabled = NO;
    [menu addItem:self.songItem];

    [menu addItem:[NSMenuItem separatorItem]];

    self.toggleItem = [[NSMenuItem alloc] initWithTitle:@"Oynat / Duraklat" action:@selector(onToggle:) keyEquivalent:@""];
    self.toggleItem.target = self;
    [menu addItem:self.toggleItem];

    self.nextItem = [[NSMenuItem alloc] initWithTitle:@"Sonraki" action:@selector(onNext:) keyEquivalent:@""];
    self.nextItem.target = self;
    [menu addItem:self.nextItem];

    self.prevItem = [[NSMenuItem alloc] initWithTitle:@"Önceki" action:@selector(onPrev:) keyEquivalent:@""];
    self.prevItem.target = self;
    [menu addItem:self.prevItem];

    [menu addItem:[NSMenuItem separatorItem]];

    NSMenuItem *openItem = [[NSMenuItem alloc] initWithTitle:@"Tını'yı Aç" action:@selector(onOpen:) keyEquivalent:@""];
    openItem.target = self;
    [menu addItem:openItem];

    NSMenuItem *quitItem = [[NSMenuItem alloc] initWithTitle:@"Çık" action:@selector(onQuit:) keyEquivalent:@""];
    quitItem.target = self;
    [menu addItem:quitItem];

    item.menu = menu;
    self.statusItem = item;
}

- (void)removeStatusItem {
    if (self.statusItem != nil) {
        [[NSStatusBar systemStatusBar] removeStatusItem:self.statusItem];
        self.statusItem = nil;
    }
}

@end

static TiniTrayController *g_tray = nil;

static NSImage *make_icon_image(const uint8_t *rgba, uint32_t size) {
    if (!rgba || size == 0) return nil;
    NSBitmapImageRep *rep = [[NSBitmapImageRep alloc]
        initWithBitmapDataPlanes:NULL
                      pixelsWide:size
                      pixelsHigh:size
                   bitsPerSample:8
                 samplesPerPixel:4
                        hasAlpha:YES
                        isPlanar:NO
                  colorSpaceName:NSCalibratedRGBColorSpace
                     bytesPerRow:size * 4
                    bitsPerPixel:32];
    if (!rep) return nil;
    memcpy(rep.bitmapData, rgba, (size_t)size * (size_t)size * 4);
    NSImage *img = [[NSImage alloc] initWithSize:NSMakeSize(18.0, 18.0)];
    [img addRepresentation:rep];
    return img;
}

void tini_macos_tray_init(int32_t shown, const uint8_t *rgba, uint32_t size, TiniTrayCallback cb, void *user_data) {
    NSData *copy = (rgba && size > 0) ? [NSData dataWithBytes:rgba length:(size_t)size * (size_t)size * 4] : nil;
    dispatch_async(dispatch_get_main_queue(), ^{
        if (!g_tray) {
            g_tray = [[TiniTrayController alloc] init];
        }
        g_tray.callback = cb;
        g_tray.userData = user_data;
        [[NSAppleEventManager sharedAppleEventManager] setEventHandler:g_tray
                                                           andSelector:@selector(onReopen:withReply:)
                                                         forEventClass:kCoreEventClass
                                                            andEventID:kAEReopenApplication];
        if (copy) {
            g_tray.iconImage = make_icon_image((const uint8_t *)copy.bytes, size);
        }
        if (shown) {
            [g_tray ensureStatusItem];
        } else {
            [g_tray removeStatusItem];
        }
    });
}

void tini_macos_tray_set_shown(int32_t shown) {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (!g_tray) return;
        if (shown) {
            [g_tray ensureStatusItem];
        } else {
            [g_tray removeStatusItem];
        }
    });
}

void tini_macos_tray_update(const char *label, int32_t is_playing, int32_t has_song, int32_t has_next) {
    NSString *nsLabel = label ? [NSString stringWithUTF8String:label] : @"Tını";
    dispatch_async(dispatch_get_main_queue(), ^{
        if (!g_tray || !g_tray.statusItem) return;
        g_tray.statusItem.button.toolTip = nsLabel;
        g_tray.songItem.title = nsLabel;
        g_tray.toggleItem.title = is_playing ? @"Duraklat" : @"Oynat";
        g_tray.toggleItem.enabled = (has_song != 0);
        g_tray.nextItem.enabled = (has_next != 0);
        g_tray.prevItem.enabled = (has_song != 0);
    });
}

void tini_macos_tray_shutdown(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (g_tray) {
            [[NSAppleEventManager sharedAppleEventManager] removeEventHandlerForEventClass:kCoreEventClass
                                                                                andEventID:kAEReopenApplication];
            [g_tray removeStatusItem];
            g_tray.callback = NULL;
            g_tray.userData = NULL;
            g_tray = nil;
        }
    });
}

void tini_macos_activate_app(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        [[NSApplication sharedApplication] activateIgnoringOtherApps:YES];
    });
}

// Anahtar Zinciri'ndeki bir parolayı okur. macOS gerekirse kullanıcıya Tını'nın adıyla sorar;
// o sırada çağıran thread bekler. Dönen değer 0 ise `out` doludur.
int32_t tini_macos_keychain_password(const char *name, const char *account, uint8_t *out, size_t size, size_t *length) {
    @autoreleasepool {
        NSDictionary *query = @{
            (__bridge id)kSecClass : (__bridge id)kSecClassGenericPassword,
            (__bridge id)kSecAttrService : @(name),
            (__bridge id)kSecAttrAccount : @(account),
            (__bridge id)kSecMatchLimit : (__bridge id)kSecMatchLimitOne,
            (__bridge id)kSecReturnData : @YES,
        };
        CFTypeRef found = NULL;
        OSStatus status = SecItemCopyMatching((__bridge CFDictionaryRef)query, &found);
        if (status != errSecSuccess) return status;
        NSData *data = CFBridgingRelease(found);
        if (data.length > size) return errSecBufferTooSmall;
        memcpy(out, data.bytes, data.length);
        *length = data.length;
        return errSecSuccess;
    }
}

// macOS'un klasör seçme penceresini `path`te açar. Kullanıcı onaylarsa macOS yalnızca o klasörü
// bu uygulamaya açar. Ana thread'den çağırma: pencere kapanana kadar bekler. 1: o klasör seçildi.
int32_t tini_macos_ask_folder(const char *path, const char *message, const char *button) {
    NSURL *wanted = [NSURL fileURLWithPath:@(path) isDirectory:YES];
    NSString *text = @(message), *label = @(button);
    static NSURL *granted = nil; // izin bu adres yaşadıkça geçerli olabilir
    __block BOOL chosen = NO;
    dispatch_semaphore_t closed = dispatch_semaphore_create(0);
    dispatch_async(dispatch_get_main_queue(), ^{
        NSOpenPanel *panel = [NSOpenPanel openPanel];
        panel.canChooseFiles = NO;
        panel.canChooseDirectories = YES;
        panel.allowsMultipleSelection = NO;
        panel.directoryURL = wanted;
        panel.message = text;
        panel.prompt = label;
        [panel beginWithCompletionHandler:^(NSModalResponse response) {
            if (response == NSModalResponseOK && [panel.URL.path isEqualToString:wanted.path]) {
                granted = panel.URL;
                chosen = YES;
            }
            dispatch_semaphore_signal(closed);
        }];
    });
    dispatch_semaphore_wait(closed, DISPATCH_TIME_FOREVER);
    return chosen ? 1 : 0;
}

// Kes/kopyala/yapıştır kısayolları macOS'ta menüden geçiyor; bu menü yoksa giriş sayfasında çalışmıyorlar.
void tini_macos_add_edit_menu(void) {
    NSMenu *bar = [NSApp mainMenu];
    if (!bar) {
        bar = [[NSMenu alloc] initWithTitle:@""];
        [NSApp setMainMenu:bar];
    }
    NSMenu *edit = [[NSMenu alloc] initWithTitle:@"Düzen"];
    [edit addItemWithTitle:@"Geri Al" action:@selector(undo:) keyEquivalent:@"z"];
    [edit addItemWithTitle:@"Yinele" action:@selector(redo:) keyEquivalent:@"Z"];
    [edit addItem:[NSMenuItem separatorItem]];
    [edit addItemWithTitle:@"Kes" action:@selector(cut:) keyEquivalent:@"x"];
    [edit addItemWithTitle:@"Kopyala" action:@selector(copy:) keyEquivalent:@"c"];
    [edit addItemWithTitle:@"Yapıştır" action:@selector(paste:) keyEquivalent:@"v"];
    [edit addItemWithTitle:@"Tümünü Seç" action:@selector(selectAll:) keyEquivalent:@"a"];
    NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:@"Düzen" action:nil keyEquivalent:@""];
    item.submenu = edit;
    [bar addItem:item];
}

void tini_macos_start_window_drag(void) {
    NSWindow *win = [NSApp keyWindow];
    if (!win) win = [NSApp mainWindow];
    if (!win) {
        for (NSWindow *w in [NSApp windows]) {
            if (w.isVisible) { win = w; break; }
        }
    }
    if (!win) return;

    NSEvent *cur = [NSApp currentEvent];
    if (cur && (cur.type == NSEventTypeLeftMouseDown || cur.type == NSEventTypeLeftMouseDragged)) {
        [win performWindowDragWithEvent:cur];
        return;
    }
    NSPoint screenPt = [NSEvent mouseLocation];
    NSPoint winPt = [win convertPointFromScreen:screenPt];
    NSEvent *ev = [NSEvent mouseEventWithType:NSEventTypeLeftMouseDown
                                     location:winPt
                                modifierFlags:0
                                    timestamp:[[NSProcessInfo processInfo] systemUptime]
                                 windowNumber:win.windowNumber
                                      context:nil
                                  eventNumber:0
                                   clickCount:1
                                     pressure:1.0];
    if (ev) {
        [win performWindowDragWithEvent:ev];
    }
}

// ---------------- Native Hardware Video Player (AVFoundation) ----------------
// Status enum: 0=Empty, 1=Loading, 2=Ready, 3=Failed

@interface TiniVideoView : NSView
@property (nonatomic, strong) AVPlayerLayer *playerLayer;
@end

@implementation TiniVideoView

- (instancetype)initWithFrame:(NSRect)frame {
    self = [super initWithFrame:frame];
    if (self) {
        self.wantsLayer = YES;
        self.layer.backgroundColor = [NSColor colorWithWhite:0.05 alpha:1.0].CGColor;
        self.layer.cornerRadius = 12.0;
        self.layer.masksToBounds = YES;
        self.playerLayer = [AVPlayerLayer layer];
        self.playerLayer.videoGravity = AVLayerVideoGravityResizeAspect;
        self.playerLayer.frame = self.bounds;
        self.playerLayer.autoresizingMask = kCALayerWidthSizable | kCALayerHeightSizable;
        [self.layer addSublayer:self.playerLayer];
    }
    return self;
}

- (void)layout {
    [super layout];
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    self.playerLayer.frame = self.bounds;
    [CATransaction commit];
}

// Tüm tıklama/hover olayları egui'ye geçsin (oynat/duraklat, kısayollar, sürükleme).
- (NSView *)hitTest:(NSPoint)point {
    (void)point;
    return nil;
}

@end

@interface TiniVideoController : NSObject
@property (nonatomic, strong) AVPlayer *player;
@property (nonatomic, strong) TiniVideoView *view;
@property (nonatomic, assign) double lastSeekAt;
@property (nonatomic, assign) BOOL seeking;
@property (nonatomic, assign) NSRect lastCutout;
@end

@implementation TiniVideoController

- (NSWindow *)mainWindow {
    for (NSWindow *w in [NSApp windows]) {
        if ([w.title isEqualToString:@"Tını"]) {
            return w;
        }
    }
    if ([NSApp mainWindow]) return [NSApp mainWindow];
    for (NSWindow *w in [NSApp windows]) {
        if (w.isVisible) return w;
    }
    return nil;
}

- (void)ensureCreated {
    if (!self.player) {
        self.player = [[AVPlayer alloc] init];
        self.player.muted = YES;
        self.player.actionAtItemEnd = AVPlayerActionAtItemEndPause;
        self.player.automaticallyWaitsToMinimizeStalling = YES;
    }
    if (!self.view) {
        self.view = [[TiniVideoView alloc] initWithFrame:NSZeroRect];
        self.view.hidden = YES;
        self.view.playerLayer.player = self.player;
    }
}

- (void)loadURL:(NSString *)urlStr userAgent:(NSString *)ua startSecs:(double)startSecs {
    [self ensureCreated];
    self.view.hidden = YES;
    self.seeking = NO;
    self.lastSeekAt = 0.0;
    NSURL *url = [NSURL URLWithString:urlStr];
    if (!url) {
        [self.player replaceCurrentItemWithPlayerItem:nil];
        return;
    }
    NSDictionary *headers = ua.length > 0 ? @{@"User-Agent": ua} : @{};
    AVURLAsset *asset = [AVURLAsset URLAssetWithURL:url
                                            options:@{@"AVURLAssetHTTPHeaderFieldsKey": headers}];
    AVPlayerItem *item = [AVPlayerItem playerItemWithAsset:asset];
    item.preferredForwardBufferDuration = 6.0;
    [self.player replaceCurrentItemWithPlayerItem:item];
    self.player.muted = YES;
    if (startSecs > 0.25) {
        CMTime to = CMTimeMakeWithSeconds(startSecs, 600);
        [self.player seekToTime:to toleranceBefore:kCMTimeZero toleranceAfter:kCMTimeZero];
    }
}

- (void)syncVisible:(BOOL)visible x:(double)x y:(double)y w:(double)w h:(double)h
                 cx:(double)cx cy:(double)cy cw:(double)cw ch:(double)ch
            playing:(BOOL)playing audioSecs:(double)audioSecs speed:(double)speed {
    if (!self.player || !self.view) return;
    NSWindow *win = [self mainWindow];
    if (!visible || !win || !win.isVisible || win.isMiniaturized || w <= 2.0 || h <= 2.0) {
        if (!self.view.hidden) self.view.hidden = YES;
        if (self.player.rate != 0.0f) self.player.rate = 0.0f;
        return;
    }

    NSView *content = win.contentView;
    if (!content) return;
    if (self.view.superview != content) {
        [self.view removeFromSuperview];
        [content addSubview:self.view positioned:NSWindowAbove relativeTo:nil];
    }

    CGFloat ny = content.isFlipped ? (CGFloat)y : (content.bounds.size.height - (CGFloat)y - (CGFloat)h);
    NSRect targetFrame = NSMakeRect((CGFloat)x, ny, (CGFloat)w, (CGFloat)h);
    BOOL frameChanged = !NSEqualRects(self.view.frame, targetFrame);
    if (frameChanged) {
        [CATransaction begin];
        [CATransaction setDisableActions:YES];
        self.view.frame = targetFrame;
        self.view.playerLayer.frame = self.view.bounds;
        [CATransaction commit];
    }

    // Arama önerileri gibi açılır bir alan videonun üstüne geliyorsa yalnızca o alanı GPU'da oy;
    // video siyah ekrana düşmeden arkasında canlı akmaya devam eder.
    NSRect cutout = (cw > 1.0 && ch > 1.0) ? NSMakeRect((CGFloat)cx, (CGFloat)cy, (CGFloat)cw, (CGFloat)ch) : NSZeroRect;
    if (frameChanged || !NSEqualRects(self.lastCutout, cutout)) {
        self.lastCutout = cutout;
        [CATransaction begin];
        [CATransaction setDisableActions:YES];
        if (cutout.size.width > 1.0 && cutout.size.height > 1.0) {
            // CAShapeLayer maske yolu alt-sol orijinlidir (y=0 altta, y=h üstte).
            CGFloat rx = (CGFloat)(cx - x);
            CGFloat ry = (CGFloat)(h - (cy - y) - ch);
            CGRect hole = CGRectMake(rx, ry, (CGFloat)cw, (CGFloat)ch);
            CGMutablePathRef path = CGPathCreateMutable();
            CGPathAddRect(path, NULL, self.view.bounds);
            CGFloat rad = fmin(10.0, fmin(hole.size.width, hole.size.height) * 0.5);
            CGPathAddRoundedRect(path, NULL, hole, rad, rad);
            CAShapeLayer *mask = [CAShapeLayer layer];
            mask.frame = self.view.bounds;
            mask.fillRule = kCAFillRuleEvenOdd;
            mask.path = path;
            CGPathRelease(path);
            self.view.layer.mask = mask;
        } else {
            self.view.layer.mask = nil;
        }
        [CATransaction commit];
    }

    AVPlayerItem *item = self.player.currentItem;
    if (!item || item.status != AVPlayerItemStatusReadyToPlay) {
        if (!self.view.hidden) self.view.hidden = YES;
        if (self.player.rate != 0.0f) self.player.rate = 0.0f;
        return;
    }

    if (self.view.hidden) {
        self.view.hidden = NO;
    }

    double dur = CMTimeGetSeconds(item.duration);
    double target = audioSecs;
    if (isfinite(dur) && dur > 0.5 && target > dur - 0.15) {
        target = dur - 0.15;
    }
    double cur = CMTimeGetSeconds(self.player.currentTime);
    double now = CACurrentMediaTime();
    if (isfinite(cur) && fabs(cur - target) > 0.45 && !self.seeking && (now - self.lastSeekAt) > 0.75) {
        self.seeking = YES;
        self.lastSeekAt = now;
        CMTime to = CMTimeMakeWithSeconds(target, 600);
        __weak TiniVideoController *weakSelf = self;
        [self.player seekToTime:to toleranceBefore:kCMTimeZero toleranceAfter:kCMTimeZero completionHandler:^(BOOL finished) {
            (void)finished;
            dispatch_async(dispatch_get_main_queue(), ^{
                weakSelf.seeking = NO;
            });
        }];
    }

    float wantRate = playing ? (float)speed : 0.0f;
    if (fabsf(self.player.rate - wantRate) > 0.02f) {
        self.player.rate = wantRate;
    }
}

- (void)seekTo:(double)secs {
    if (!self.player || !self.player.currentItem) return;
    self.seeking = YES;
    self.lastSeekAt = CACurrentMediaTime();
    CMTime to = CMTimeMakeWithSeconds(secs, 600);
    __weak TiniVideoController *weakSelf = self;
    [self.player seekToTime:to toleranceBefore:kCMTimeZero toleranceAfter:kCMTimeZero completionHandler:^(BOOL finished) {
        (void)finished;
        dispatch_async(dispatch_get_main_queue(), ^{
            weakSelf.seeking = NO;
        });
    }];
}

- (int32_t)status {
    if (!self.player || !self.player.currentItem) return 0;
    switch (self.player.currentItem.status) {
        case AVPlayerItemStatusUnknown: return 1;
        case AVPlayerItemStatusReadyToPlay: return 2;
        case AVPlayerItemStatusFailed: return 3;
    }
    return 0;
}

- (void)stop {
    if (self.player) {
        self.player.rate = 0.0f;
        [self.player replaceCurrentItemWithPlayerItem:nil];
    }
    if (self.view) {
        self.view.hidden = YES;
        self.view.layer.mask = nil;
        [self.view removeFromSuperview];
    }
    self.lastCutout = NSZeroRect;
    self.seeking = NO;
    self.lastSeekAt = 0.0;
}

@end

static TiniVideoController *g_video = nil;

static TiniVideoController *video_controller(void) {
    if (!g_video) {
        g_video = [[TiniVideoController alloc] init];
    }
    return g_video;
}

void tini_macos_video_load(const char *url, const char *user_agent, double start_secs) {
    NSString *nsUrl = url ? [NSString stringWithUTF8String:url] : @"";
    NSString *nsUa = user_agent ? [NSString stringWithUTF8String:user_agent] : @"Mozilla/5.0";
    void (^work)(void) = ^{
        [video_controller() loadURL:nsUrl userAgent:nsUa startSecs:start_secs];
    };
    if ([NSThread isMainThread]) work();
    else dispatch_async(dispatch_get_main_queue(), work);
}

void tini_macos_video_sync(int32_t visible, double x, double y, double w, double h,
                           double cx, double cy, double cw, double ch,
                           int32_t playing, double audio_secs, double speed) {
    void (^work)(void) = ^{
        [video_controller() syncVisible:(visible != 0) x:x y:y w:w h:h
                                     cx:cx cy:cy cw:cw ch:ch
                                playing:(playing != 0) audioSecs:audio_secs speed:speed];
    };
    if ([NSThread isMainThread]) work();
    else dispatch_async(dispatch_get_main_queue(), work);
}

void tini_macos_video_seek(double secs) {
    void (^work)(void) = ^{
        [video_controller() seekTo:secs];
    };
    if ([NSThread isMainThread]) work();
    else dispatch_async(dispatch_get_main_queue(), work);
}

int32_t tini_macos_video_status(void) {
    if (!g_video) return 0;
    return [g_video status];
}

void tini_macos_video_stop(void) {
    void (^work)(void) = ^{
        if (g_video) [g_video stop];
    };
    if ([NSThread isMainThread]) work();
    else dispatch_async(dispatch_get_main_queue(), work);
}

// Pencereye çizim; kullanan taraf `src/strips.rs`. Her şerit bir CALayer, içeriği bir IOSurface:
// macOS onu kopyalamadan gösteriyor. Ekrandaki şeridin üstüne çizilmez, yedeğe çizilip değiştirilir.
@interface TiniSheet : NSObject {
@public
    IOSurface *surface;
    NSNumber *strip; // içindeki resmin ait olduğu şerit
    CGRect late;     // o resimde, ekrandakine göre eski kalan yer
    double retired;  // ekrandan çekildiği an
}
@end

@implementation TiniSheet
@end

static CGRect tini_rect(const int32_t edges[4]) {
    return CGRectMake(edges[0], edges[1], edges[2] - edges[0], edges[3] - edges[1]);
}

@interface TiniStrips : NSObject
@end

@implementation TiniStrips {
    CALayer *_box;
    NSMutableArray<CALayer *> *_layers;
    NSMutableDictionary<NSNumber *, TiniSheet *> *_shown;
    NSMutableDictionary<NSNumber *, TiniSheet *> *_drawn; // çizildi, henüz gösterilmedi
    NSMutableArray<TiniSheet *> *_spare;                  // en eskisi başta
    uint32_t _width, _height, _strip;
    double _scale;
    BOOL _moved, _trimming;
}

- (instancetype)initWithView:(NSView *)view {
    self = [super init];
    view.wantsLayer = YES;
    if (!view.layer) return nil;
    // Görünümün kendi resmine ihtiyacımız yok; yoksa macOS pencere boyunda boş bir tane daha tutuyor.
    view.layerContentsRedrawPolicy = NSViewLayerContentsRedrawNever;
    view.layer.contents = nil;
    _box = [CALayer layer];
    _box.anchorPoint = CGPointZero;
    _box.masksToBounds = YES;
    _box.geometryFlipped = !view.layer.contentsAreFlipped; // y aşağı doğru artsın
    // En alta: pencere kapanıp açılınca çizim, üstündeki videoyu örtmesin.
    [view.layer insertSublayer:_box atIndex:0];
    _layers = [NSMutableArray array];
    _shown = [NSMutableDictionary dictionary];
    _drawn = [NSMutableDictionary dictionary];
    _spare = [NSMutableArray array];
    return self;
}

- (void)resizeTo:(uint32_t)width height:(uint32_t)height strip:(uint32_t)strip scale:(double)scale {
    if (width != _width || strip != _strip) [_spare removeAllObjects];
    for (TiniSheet *sheet in _spare) sheet->strip = nil;
    _width = width;
    _height = height;
    _strip = strip;
    _scale = scale;
    [_shown removeAllObjects];
    _moved = YES; // katmanlar yeni içerikle birlikte değişsin, arada boş görünmesin
}

// Çizilecek boş yer; varsa aynı şeridin bir önceki resmi, ona eklenecek şey daha az.
- (TiniSheet *)blankFor:(NSNumber *)index {
    TiniSheet *found = nil;
    for (TiniSheet *sheet in _spare) {
        if (sheet->surface.isInUse) continue; // ekran hâlâ gösteriyor
        BOOL same = [sheet->strip isEqual:index];
        if (same || !found) found = sheet;
        if (same) break;
    }
    if (found) {
        [_spare removeObjectIdenticalTo:found];
        return found;
    }
    IOSurface *surface = [[IOSurface alloc] initWithProperties:@{
        IOSurfacePropertyKeyWidth : @(_width),
        IOSurfacePropertyKeyHeight : @(_strip),
        IOSurfacePropertyKeyBytesPerElement : @4,
        IOSurfacePropertyKeyPixelFormat : @((uint32_t)'BGRA'),
    }];
    // Söylenmezse macOS ekranın geniş renklerini kullanıyor, her şey olduğundan canlı görünüyor.
    CGColorSpaceRef colors = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CFPropertyListRef named = CGColorSpaceCopyPropertyList(colors);
    if (surface && named) IOSurfaceSetValue((__bridge IOSurfaceRef)surface, kIOSurfaceColorSpace, named);
    if (named) CFRelease(named);
    CGColorSpaceRelease(colors);
    if (!surface) return nil;
    found = [TiniSheet new];
    found->surface = surface;
    return found;
}

// `changed`: şeritte yeniden çizilecek yerlerin tamamını saran, `fresh`: içi baştan sona çizilecek
// dikdörtgen.
- (uint32_t *)lock:(size_t)at changed:(CGRect)changed fresh:(CGRect)fresh stride:(size_t *)stride {
    NSNumber *index = @(at);
    TiniSheet *sheet = [self blankFor:index], *shown = _shown[index];
    if (!sheet || [sheet->surface lockWithOptions:0 seed:NULL] != KERN_SUCCESS) return NULL;
    size_t row = (size_t)sheet->surface.bytesPerRow;
    CGRect whole = CGRectMake(0, 0, _width, MIN(_strip, _height - at * _strip));
    CGRect late = [sheet->strip isEqual:index] ? CGRectIntersection(sheet->late, whole) : whole;
    if (shown && !CGRectIsEmpty(late) && !CGRectContainsRect(fresh, late)
        && [shown->surface lockWithOptions:kIOSurfaceLockReadOnly seed:NULL] == KERN_SUCCESS) {
        size_t left = (size_t)CGRectGetMinX(late) * 4, bytes = (size_t)CGRectGetWidth(late) * 4;
        for (size_t y = (size_t)CGRectGetMinY(late); y < (size_t)CGRectGetMaxY(late); y++) {
            memcpy((char *)sheet->surface.baseAddress + y * row + left,
                   (const char *)shown->surface.baseAddress + y * row + left, bytes);
        }
        [shown->surface unlockWithOptions:kIOSurfaceLockReadOnly seed:NULL];
    }
    sheet->strip = index;
    sheet->late = changed; // gösterilene kadar: bu karede değişen yer
    _drawn[index] = sheet;
    *stride = row / 4;
    return sheet->surface.baseAddress;
}

- (void)present {
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    if (_moved) [self layOut];
    double now = CACurrentMediaTime();
    for (NSNumber *index in _drawn) {
        TiniSheet *sheet = _drawn[index], *old = _shown[index];
        [sheet->surface unlockWithOptions:0 seed:NULL];
        _layers[index.unsignedIntegerValue].contents = sheet->surface;
        _shown[index] = sheet;
        if (old) {
            old->retired = now;
            old->late = CGRectNull;
            [_spare addObject:old];
        }
        // Yedekteki eski resimlerde bu karede değişen yer eksik kaldı.
        for (TiniSheet *spare in _spare) {
            if ([spare->strip isEqual:index]) spare->late = CGRectUnion(spare->late, sheet->late);
        }
    }
    [_drawn removeAllObjects];
    [CATransaction commit];
    [self trimLater];
}

- (void)layOut {
    _moved = NO;
    _box.bounds = CGRectMake(0, 0, _width / _scale, _height / _scale);
    _box.position = CGPointZero;
    NSUInteger count = (_height + _strip - 1) / _strip;
    while (_layers.count > count) {
        [_layers.lastObject removeFromSuperlayer];
        [_layers removeLastObject];
    }
    while (_layers.count < count) {
        CALayer *layer = [CALayer layer];
        layer.anchorPoint = CGPointZero;
        layer.contentsGravity = kCAGravityTopLeft;
        layer.opaque = YES;
        [_box addSublayer:layer];
        [_layers addObject:layer];
    }
    [_layers enumerateObjectsUsingBlock:^(CALayer *layer, NSUInteger i, BOOL *stop) {
        (void)stop;
        layer.contentsScale = self->_scale;
        layer.bounds = CGRectMake(0, 0, self->_width / self->_scale, self->_strip / self->_scale);
        layer.position = CGPointMake(0, i * self->_strip / self->_scale);
    }];
}

// Kaydırma bitince yedekler boşuna yer tutmasın. Yedek kalmayınca kendiliğinden durur.
- (void)trimLater {
    if (_trimming || !_spare.count) return;
    _trimming = YES;
    __weak TiniStrips *weak = self;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
        [weak trim];
    });
}

- (void)trim {
    _trimming = NO;
    double limit = CACurrentMediaTime() - 1;
    while (_spare.count && _spare[0]->retired < limit) [_spare removeObjectAtIndex:0];
    [self trimLater];
}

- (void)dealloc {
    [_box removeFromSuperlayer];
    // Ekran sunucusu gizli pencerenin son görüntüsünü bırakmıyor, o da bize yazılıyor. Pencere
    // ekrandan gerçekten çekilsin diye biraz bekleyip içini boşaltıyoruz.
    NSArray<TiniSheet *> *left = _shown.allValues;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC / 2), dispatch_get_main_queue(), ^{
        for (TiniSheet *sheet in left) [sheet->surface setPurgeable:kIOSurfacePurgeableEmpty oldState:NULL];
    });
}

@end

void *tini_macos_strips_new(void *view) {
    @autoreleasepool {
        return (void *)CFBridgingRetain([[TiniStrips alloc] initWithView:(__bridge NSView *)view]);
    }
}

void tini_macos_strips_resize(void *strips, uint32_t width, uint32_t height, uint32_t strip, double scale) {
    @autoreleasepool {
        [(__bridge TiniStrips *)strips resizeTo:width height:height strip:strip scale:scale];
    }
}

uint32_t *tini_macos_strips_lock(void *strips, size_t index, const int32_t changed[4],
                                 const int32_t fresh[4], size_t *stride) {
    @autoreleasepool {
        return [(__bridge TiniStrips *)strips lock:index
                                           changed:tini_rect(changed)
                                             fresh:tini_rect(fresh)
                                            stride:stride];
    }
}

void tini_macos_strips_present(void *strips) {
    @autoreleasepool {
        [(__bridge TiniStrips *)strips present];
    }
}

void tini_macos_strips_free(void *strips) {
    @autoreleasepool {
        CFBridgingRelease(strips);
    }
}
