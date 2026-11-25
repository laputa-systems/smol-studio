// Measure the empty VM process on macOS using the same counters at both ends.
#include <libproc.h>
#include <mach/mach_time.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/resource.h>
#include <time.h>
#include <unistd.h>

int main(int argc, char **argv) {
    if (argc != 3) return 2;
    pid_t pid = atoi(argv[1]);
    int duration = atoi(argv[2]);
    if (pid <= 0 || duration <= 0) return 2;
    mach_timebase_info_data_t scale;
    struct rusage_info_v6 a, b;
    if (mach_timebase_info(&scale) ||
        proc_pid_rusage(pid, RUSAGE_INFO_V6, (rusage_info_t *)&a)) return 1;
    uint64_t start = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    if (sleep(duration) ||
        proc_pid_rusage(pid, RUSAGE_INFO_V6, (rusage_info_t *)&b) ||
        a.ri_proc_start_abstime != b.ri_proc_start_abstime) return 1;
    double elapsed = (clock_gettime_nsec_np(CLOCK_UPTIME_RAW) - start) / 1e9;
    double cpu = (double)(b.ri_user_time - a.ri_user_time +
                          b.ri_system_time - a.ri_system_time) * scale.numer / scale.denom / 1e9;
    double joules = (b.ri_energy_nj - a.ri_energy_nj) / 1e9;
    printf("elapsed_s,vm_cpu_s,energy_j,average_mw\n%.6f,%.6f,%.9f,%.6f\n",
           elapsed, cpu, joules, 1000 * joules / elapsed);
    return 0;
}
