#import <AppKit/AppKit.h>
#import <os/lock.h>
#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>

#define MAX_COVERS 32

static NSMutableDictionary<NSNumber *, NSWindow *> *covers;

static os_unfair_lock shownLock = OS_UNFAIR_LOCK_INIT;
static uint32_t shown[MAX_COVERS];
static size_t shownCount;

static _Atomic uint64_t requested;
static _Atomic uint64_t done;
static _Atomic uint64_t generation;

static NSScreen *screenOf(CGDirectDisplayID display) {
    for (NSScreen *s in NSScreen.screens) {
        NSNumber *n = s.deviceDescription[@"NSScreenNumber"];
        if ([n isKindOfClass:NSNumber.class] && n.unsignedIntValue == display) return s;
    }
    return nil;
}

static NSWindow *makeCover(NSRect frame) {
    NSWindow *w = [[NSWindow alloc] initWithContentRect:frame
                                              styleMask:NSWindowStyleMaskBorderless
                                                backing:NSBackingStoreBuffered
                                                  defer:NO];
    w.releasedWhenClosed = NO;
    w.opaque = NO;
    w.backgroundColor = [NSColor colorWithWhite:0 alpha:0.999];
    w.hasShadow = NO;
    w.level = CGWindowLevelForKey(kCGMaximumWindowLevelKey);
    w.ignoresMouseEvents = YES;
    w.canHide = NO;
    w.excludedFromWindowsMenu = YES;
    w.animationBehavior = NSWindowAnimationBehaviorNone;
    w.tabbingMode = NSWindowTabbingModeDisallowed;
    w.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorStationary |
                           NSWindowCollectionBehaviorIgnoresCycle | NSWindowCollectionBehaviorFullScreenAuxiliary;
    return w;
}

static int compareNumbers(const void *a, const void *b) {
    uint32_t x = *(const uint32_t *)a, y = *(const uint32_t *)b;
    return (x > y) - (x < y);
}

static void apply(NSArray<NSNumber *> *wanted, uint64_t ticket) {
    NSMutableDictionary<NSNumber *, NSWindow *> *keep = [NSMutableDictionary dictionary];
    for (NSNumber *display in wanted) {
        if (keep.count >= MAX_COVERS) break;
        NSScreen *screen = screenOf(display.unsignedIntValue);
        if (!screen) continue;
        NSWindow *w = covers[display];
        if (!w) w = makeCover(screen.frame);
        if (!NSEqualRects(w.frame, screen.frame)) [w setFrame:screen.frame display:YES];
        [w orderFrontRegardless];
        keep[display] = w;
    }
    for (NSNumber *display in covers) {
        if (keep[display] == nil) {
            NSWindow *w = covers[display];
            [w orderOut:nil];
            [w close];
        }
    }
    covers = keep;

    uint32_t numbers[MAX_COVERS];
    size_t n = 0;
    for (NSWindow *w in keep.allValues) {
        NSInteger wn = w.windowNumber;
        if (wn > 0) numbers[n++] = (uint32_t)wn;
    }
    qsort(numbers, n, sizeof numbers[0], compareNumbers);
    os_unfair_lock_lock(&shownLock);
    bool changed = n != shownCount || memcmp(numbers, shown, n * sizeof numbers[0]) != 0;
    memcpy(shown, numbers, n * sizeof numbers[0]);
    shownCount = n;
    os_unfair_lock_unlock(&shownLock);
    if (changed) atomic_fetch_add(&generation, 1);
    atomic_store(&done, ticket);
}

uint64_t ah_cover(const uint32_t *displays, size_t count) {
    NSMutableArray<NSNumber *> *wanted = [NSMutableArray arrayWithCapacity:count];
    for (size_t i = 0; i < count; i++) [wanted addObject:@(displays[i])];
    uint64_t ticket = atomic_fetch_add(&requested, 1) + 1;
    dispatch_async(dispatch_get_main_queue(), ^{
        @autoreleasepool {
            apply(wanted, ticket);
        }
    });
    return ticket;
}

uint64_t ah_cover_done(void) { return atomic_load(&done); }

uint64_t ah_cover_generation(void) { return atomic_load(&generation); }

size_t ah_cover_windows(uint32_t *windows, size_t capacity) {
    os_unfair_lock_lock(&shownLock);
    size_t n = shownCount;
    memcpy(windows, shown, (n < capacity ? n : capacity) * sizeof shown[0]);
    os_unfair_lock_unlock(&shownLock);
    return n;
}

void ah_run_on_main_async(void (*fn)(void *), void *ctx) {
    if (!fn) return;
    dispatch_async(dispatch_get_main_queue(), ^{
        @autoreleasepool {
            fn(ctx);
        }
    });
}
