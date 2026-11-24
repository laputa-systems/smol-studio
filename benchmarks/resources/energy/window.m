// Run in the logged-in macOS GUI session. Only benchmark app names/counts are logged.
#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#include <stdio.h>
#include <string.h>

int main(int argc, char **argv) {
    @autoreleasepool {
        BOOL hide = argc == 2 && strcmp(argv[1], "--hide") == 0;
        if (argc != 1 && !hide) return 2;
        NSArray *bundles = @[@"com.smolmachines.studio", @"com.docker.docker", @"dev.kdrag0n.MacVirt"];
        NSArray *names = @[@"Docker Desktop", @"Smol Studio", @"OrbStack"];
        NSMutableArray *apps = [NSMutableArray array];
        for (NSRunningApplication *app in NSWorkspace.sharedWorkspace.runningApplications) {
            if (![bundles containsObject:app.bundleIdentifier] && ![names containsObject:app.localizedName]) continue;
            if (hide && !app.hidden) [app hide];
            [apps addObject:@{@"name":app.localizedName ?: @"", @"hidden":@(app.hidden), @"active":@(app.active)}];
        }
        NSArray *windows = CFBridgingRelease(CGWindowListCopyWindowInfo(
            kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID));
        if (!windows) { fputs("Window list unavailable in this login session\n", stderr); return 1; }
        NSMutableArray *visible = [NSMutableArray array];
        for (NSDictionary *win in windows) {
            NSString *owner = win[(__bridge NSString *)kCGWindowOwnerName];
            if ([win[(__bridge NSString *)kCGWindowLayer] intValue] == 0 &&
                ([names containsObject:owner] || [owner isEqual:@"smol-studio"] || [owner isEqual:@"Docker"]))
                [visible addObject:owner];
        }
        NSDictionary *row = @{@"unix_time":@((long long)NSDate.date.timeIntervalSince1970),
                              @"apps":apps, @"visible":visible, @"requested_hide":@(hide)};
        NSData *json = [NSJSONSerialization dataWithJSONObject:row options:0 error:nil];
        if (!json) return 1;
        fwrite(json.bytes, 1, json.length, stdout);
        putchar('\n');
        return 0;
    }
}
