// Record host conditions once per minute while the desktop benchmark runs.
#import <Foundation/Foundation.h>
#import <IOKit/ps/IOPowerSources.h>
#include <mach/mach.h>
#include <stdio.h>
#include <time.h>
#include <unistd.h>

int main(void) {
    puts("unix_time,thermal_state,ac_power,user_ticks,system_ticks,idle_ticks,nice_ticks");
    for (;;) {
        @autoreleasepool {
            host_cpu_load_info_data_t load;
            mach_msg_type_number_t count = HOST_CPU_LOAD_INFO_COUNT;
            mach_port_t host = mach_host_self();
            kern_return_t status = host_statistics(host, HOST_CPU_LOAD_INFO,
                                                  (host_info_t)&load, &count);
            mach_port_deallocate(mach_task_self(), host);
            if (status != KERN_SUCCESS) return 1;
            CFTypeRef sources = IOPSCopyPowerSourcesInfo();
            if (!sources) return 1;
            CFStringRef kind = IOPSGetProvidingPowerSourceType(sources);
            int ac = kind && CFEqual(kind, CFSTR("AC Power"));
            CFRelease(sources);
            printf("%lld,%ld,%d,%u,%u,%u,%u\n", (long long)time(NULL),
                   (long)NSProcessInfo.processInfo.thermalState, ac,
                   load.cpu_ticks[CPU_STATE_USER], load.cpu_ticks[CPU_STATE_SYSTEM],
                   load.cpu_ticks[CPU_STATE_IDLE], load.cpu_ticks[CPU_STATE_NICE]);
            fflush(stdout);
        }
        sleep(60);
    }
}
