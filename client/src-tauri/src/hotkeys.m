#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <Carbon/Carbon.h>
#include <stdbool.h>

// Carbon hotkey modes form a process-wide stack. A delayed WebView drop must
// never pop another window's lease. Restore synchronously on AppKit events,
// including when the app is no longer being drawn.
@interface AHHotkeys : NSObject {
@public
    __weak NSWindow *window;
    void *token;
}
- (void)stop;
@end

static __weak AHHotkeys *owner;

@implementation AHHotkeys
- (void)stop {
    if (!token) return;
    [NSNotificationCenter.defaultCenter removeObserver:self];
    PopSymbolicHotKeyMode(token);
    token = NULL;
    owner = nil;
}
- (void)cancel:(NSNotification *)note {
    [self stop];
}
@end

static bool focused(NSWindow *w) {
    return NSThread.isMainThread && NSApp.isActive && w.isKeyWindow &&
           w.isVisible && !w.isMiniaturized;
}

bool ah_hotkeys_trusted(void) {
    // Push can return a valid token even if the system ignores the request.
    return AXIsProcessTrusted();
}

void *ah_hotkeys_acquire(void *rawView) {
    if (!NSThread.isMainThread || !ah_hotkeys_trusted()) return NULL;
    NSWindow *w = (__bridge NSWindow *)rawView;
    if (!focused(w) || owner) return NULL;
    AHHotkeys *lock = [AHHotkeys new];
    lock->window = w;
    lock->token = PushSymbolicHotKeyMode(kHIHotKeyModeAllDisabledExceptUniversalAccess);
    if (!lock->token) return NULL;
    if (!focused(w) || GetSymbolicHotKeyMode() != kHIHotKeyModeAllDisabledExceptUniversalAccess) {
        [lock stop];
        return NULL;
    }
    owner = lock;
    NSNotificationCenter *nc = NSNotificationCenter.defaultCenter;
    for (NSNotificationName name in @[NSWindowDidResignKeyNotification,
                                       NSWindowWillCloseNotification,
                                       NSWindowWillMiniaturizeNotification]) {
        [nc addObserver:lock selector:@selector(cancel:) name:name object:w];
    }
    [nc addObserver:lock selector:@selector(cancel:) name:NSApplicationWillResignActiveNotification object:NSApp];
    [nc addObserver:lock selector:@selector(cancel:) name:NSApplicationWillTerminateNotification object:NSApp];
    return (__bridge_retained void *)lock;
}

bool ah_hotkeys_active(void *raw) {
    AHHotkeys *lock = (__bridge AHHotkeys *)raw;
    if (!lock->token || !focused(lock->window)) [lock stop];
    return lock->token != NULL;
}

void ah_hotkeys_release(void *raw) {
    AHHotkeys *lock = (__bridge_transfer AHHotkeys *)raw;
    [lock stop];
}

// Each window may release only its own mode. AppKit notifications also
// synchronously pop the Carbon token when the application loses focus.
bool ah_window_hotkeys(void *raw, bool enable) {
    if (!NSThread.isMainThread) return false;
    static void *lease;
    NSWindow *w = (__bridge NSWindow *)raw;
    if (lease && !ah_hotkeys_active(lease)) {
        ah_hotkeys_release(lease);
        lease = NULL;
    }
    if (lease && ((__bridge AHHotkeys *)lease)->window != w) return false;
    if (enable && !lease) lease = ah_hotkeys_acquire(raw);
    if (!enable && lease) {
        ah_hotkeys_release(lease);
        lease = NULL;
    }
    return lease != NULL;
}
