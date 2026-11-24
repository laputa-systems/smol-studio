// Sample a fixed energy window or a desktop command and its final process counters.
#import <Foundation/Foundation.h>
#include <errno.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

extern int read_metrics(int pid, uint64_t *out);

static void fail(NSString *message) {
    fprintf(stderr, "%s\n", message.UTF8String);
    exit(1);
}

static NSString *ps(NSArray<NSString *> *arguments) {
    NSTask *task = [[NSTask alloc] init];
    task.executableURL = [NSURL fileURLWithPath:@"/bin/ps"];
    task.arguments = arguments;
    NSPipe *pipe = [NSPipe pipe];
    task.standardOutput = pipe;
    NSError *err = nil;
    if (![task launchAndReturnError:&err]) fail(err.localizedDescription);
    NSData *data = [pipe.fileHandleForReading readDataToEndOfFile];
    [task waitUntilExit];
    return [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding] ?: @"";
}

static NSSet *baseline(void) {
    NSString *path = NSProcessInfo.processInfo.environment[@"SMOL_BENCH_BASELINE"];
    NSMutableSet *lines = [NSMutableSet set];
    if (path) {
        NSError *err = nil;
        NSString *data = [NSString stringWithContentsOfFile:path encoding:NSUTF8StringEncoding error:&err];
        if (!data) fail(err.localizedDescription);
        for (NSString *line in [data componentsSeparatedByString:@"\n"]) {
            NSScanner *s = [NSScanner scannerWithString:line];
            int pid;
            NSString *exe;
            if ([s scanInt:&pid] && [s scanUpToString:@"\n" intoString:&exe])
                [lines addObject:[NSString stringWithFormat:@"%d %@", pid, exe]];
        }
    }
    return lines;
}

static void addDescendants(NSMutableSet *pids, NSDictionary *parents) {
    NSUInteger previous;
    do {
        previous = pids.count;
        for (NSNumber *pid in parents) {
            if ([pids containsObject:parents[pid]]) [pids addObject:pid];
        }
    } while (previous != pids.count);
}

// Rows hold executable, CPU nanoseconds, physical footprint and energy nanojoules.
// PID plus process start time prevents counter subtraction after PID reuse.
static NSDictionary *snapshot(NSString *app, NSSet *excluded, NSMutableDictionary *roles, BOOL commandMode) {
    NSDictionary *patterns = @{
        @"studio": @[@"/Smol Studio.app/", @"/smolvm-bin", @"/smolvm-boot", @"/smol-bin", @"/smol-studio"],
        @"docker": @[@"/Docker.app/", @"/com.docker.vmnetd", @"/com.apple.Virtualization.VirtualMachine"],
        @"orbstack": @[@"/OrbStack.app/"]
    };
    NSMutableDictionary *names = [NSMutableDictionary dictionary], *parents = [NSMutableDictionary dictionary];
    NSMutableSet *pids = [NSMutableSet set], *clients = [NSMutableSet setWithObject:@(getpid())];
    for (NSString *line in [ps(@[@"-axwwo", @"pid=,ppid=,comm="]) componentsSeparatedByString:@"\n"]) {
        NSScanner *s = [NSScanner scannerWithString:line];
        int pid, ppid;
        NSString *path;
        if (![s scanInt:&pid] || ![s scanInt:&ppid] || ![s scanUpToString:@"\n" intoString:&path]) continue;
        names[@(pid)] = path;
        parents[@(pid)] = @(ppid);
        for (NSString *pattern in patterns[app]) {
            if ([path containsString:pattern]) { [pids addObject:@(pid)]; break; }
        }
    }
    addDescendants(pids, parents);
    addDescendants(clients, parents);
    [pids minusSet:clients];
    NSMutableDictionary *rows = [NSMutableDictionary dictionary];
    NSMutableSet *seen = [NSMutableSet set];
    for (NSNumber *pid in pids) {
        NSString *path = names[pid], *exe = path.lastPathComponent;
        if ([excluded containsObject:[NSString stringWithFormat:@"%@ %@", pid, path]]) continue;
        uint64_t m[4];
        if (read_metrics(pid.intValue, m) != 0) {
            if ([exe isEqual:@"com.docker.vmnetd"] || (kill(pid.intValue, 0) && errno == ESRCH)) continue;
            fail([NSString stringWithFormat:@"Cannot read counters for %@ (PID %@)", exe, pid]);
        }
        NSString *key = [NSString stringWithFormat:@"%@:%llu", pid, (unsigned long long)m[0]];
        if ([exe isEqual:@"smol-studio"]) {
            if (!roles[key]) {
                NSString *args = ps(@[@"-p", pid.stringValue, @"-o", @"command="]);
                roles[key] = [args containsString:@"--watch-container-mounts "] ? @"smol-studio (bind watcher)" : exe;
            }
            exe = roles[key];
        }
        rows[key] = @[exe, @(m[1]), @(m[2]), @(m[3])];
        [seen addObject:exe];
    }
    NSDictionary *required = @{@"studio": @[@"smol-studio", @"smolvm-bin", @"smol-studio (bind watcher)"],
                               @"docker": @[@"Docker Desktop", @"com.docker.backend", @"com.apple.Virtualization.VirtualMachine"],
                               @"orbstack": @[@"OrbStack", @"OrbStack Helper"]};
    NSArray *needed = required[app];
    if (commandMode && ![app isEqual:@"orbstack"]) needed = @[needed.firstObject];
    for (NSString *exe in needed) if (![seen containsObject:exe]) fail([@"Missing process: " stringByAppendingString:exe]);
    return rows;
}

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (double)t.tv_sec + (double)t.tv_nsec / 1e9;
}

static FILE *newCSV(const char *path) {
    FILE *f = fopen(path, "wx");
    if (!f) { perror(path); exit(1); }
    return f;
}

int main(int argc, char **argv) {
    @autoreleasepool {
        BOOL commandMode = argc >= 6 && strcmp(argv[2], "--") == 0;
        if (!commandMode && argc != 5) fail(@"Usage: sample APP SECONDS SAMPLES.csv PROCESSES.csv or sample APP -- SAMPLES.csv PROCESSES.csv COMMAND [ARG ...]");
        NSString *app = [NSString stringWithUTF8String:argv[1]];
        if (![@[@"studio", @"docker", @"orbstack"] containsObject:app]) fail(@"Unknown app");
        char *end;
        long duration = strtol(argv[2], &end, 10);
        if (!commandMode && (*end || duration <= 0)) fail(@"Expected a positive duration in seconds");
        FILE *samples = newCSV(argv[3]), *processes = newCSV(argv[4]);
        fputs("elapsed_s,processes,footprint_bytes,cpu_delta_ns,cpu_energy_delta_nJ\n", samples);
        NSSet *excluded = baseline();
        NSMutableDictionary *roles = [NSMutableDictionary dictionary], *groups = [NSMutableDictionary dictionary];
        NSDictionary *previous = @{};
        unsigned count = 0;
        double start = 0;
        NSTask *task = nil;
        dispatch_semaphore_t finished = dispatch_semaphore_create(0);
        BOOL takeFinalSample = NO;
        if (commandMode) {
            task = [[NSTask alloc] init];
            task.executableURL = [NSURL fileURLWithPath:@"/usr/bin/env"];
            task.arguments = [NSProcessInfo.processInfo.arguments subarrayWithRange:NSMakeRange(5, argc-5)];
            task.terminationHandler = ^(NSTask *unused) { dispatch_semaphore_signal(finished); };
        }
        for (;;) {
            @autoreleasepool {
                NSDictionary *rows = snapshot(app, excluded, roles, commandMode);
                double t = now();
                if (count++ == 0) start = t;
                uint64_t memory = 0, cpu = 0, energy = 0;
                for (NSString *key in rows) {
                    NSArray *r = rows[key], *old = previous[key], *g = groups[r[0]];
                    if (old && ([r[1] unsignedLongLongValue] < [old[1] unsignedLongLongValue] ||
                                [r[3] unsignedLongLongValue] < [old[3] unsignedLongLongValue]))
                        fail(@"Process counter decreased within one process lifetime");
                    uint64_t dc = old ? [r[1] unsignedLongLongValue] - [old[1] unsignedLongLongValue] : 0;
                    uint64_t de = old ? [r[3] unsignedLongLongValue] - [old[3] unsignedLongLongValue] : 0;
                    memory += [r[2] unsignedLongLongValue]; cpu += dc; energy += de;
                    groups[r[0]] = @[@([g[0] unsignedLongLongValue] + [r[2] unsignedLongLongValue]),
                                     @([g[1] unsignedLongLongValue] + dc), @([g[2] unsignedLongLongValue] + de)];
                }
                fprintf(samples, "%.9f,%lu,%llu,%llu,%llu\n", t-start, (unsigned long)rows.count,
                        (unsigned long long)memory, (unsigned long long)cpu, (unsigned long long)energy);
                previous = rows;
                if (commandMode) {
                    if (takeFinalSample) break;
                    if (count == 1) {
                        NSError *error = nil;
                        if (![task launchAndReturnError:&error]) fail(error.localizedDescription);
                    }
                    takeFinalSample = dispatch_semaphore_wait(finished, dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC / 2)) == 0;
                } else {
                    if (t-start >= duration) break;
                    [NSThread sleepForTimeInterval:MIN(5., duration-(t-start))];
                }
            }
        }
        fputs("executable,mean_footprint_MiB,cpu_ns,cpu_energy_nJ\n", processes);
        for (NSString *exe in [[groups allKeys] sortedArrayUsingSelector:@selector(compare:)]) {
            NSArray *g = groups[exe];
            NSString *field = exe;
            if ([exe rangeOfCharacterFromSet:[NSCharacterSet characterSetWithCharactersInString:@",\"\r\n"]].location != NSNotFound)
                field = [NSString stringWithFormat:@"\"%@\"", [exe stringByReplacingOccurrencesOfString:@"\"" withString:@"\"\""]];
            fprintf(processes, "%s,%.9f,%llu,%llu\n", field.UTF8String, [g[0] doubleValue]/count/1048576.,
                    [g[1] unsignedLongLongValue], [g[2] unsignedLongLongValue]);
        }
        if (fclose(samples) || fclose(processes)) { perror("writing samples"); return 1; }
        if (commandMode) return task.terminationStatus;
    }
    return 0;
}
