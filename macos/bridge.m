// Native macOS AppKit (NSStatusBar menü çubuğu) ve MediaPlayer (medya tuşları + Şimdi Çalıyor) köprüsü.

#import <AppKit/AppKit.h>
#import <Foundation/Foundation.h>
#import <MediaPlayer/MediaPlayer.h>
#import <Security/Security.h>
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

