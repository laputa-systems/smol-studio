// Time the command and read macOS CPU counters for its VM process.
#include <libproc.h>
#include <mach/mach_time.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include <errno.h>

int main(int argc, char **argv) {
    if (argc < 3) return 2;
    pid_t vm = atoi(argv[1]);
    struct rusage_info_v6 a, b;
    if (proc_pid_rusage(vm, RUSAGE_INFO_V6, (rusage_info_t *)&a)) {
        perror("VM counters"); return 1;
    }
    uint64_t start = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    pid_t pid = fork();
    if (pid < 0) { perror("fork"); return 1; }
    if (pid == 0) {
        execvp(argv[2], argv + 2);
        perror("exec"); _exit(127);
    }
    int status;
    while (waitpid(pid, &status, 0) < 0) {
        if (errno != EINTR) { perror("waitpid"); return 1; }
    }
    uint64_t end = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    if (!WIFEXITED(status) || WEXITSTATUS(status)) return 1;
    if (proc_pid_rusage(vm, RUSAGE_INFO_V6, (rusage_info_t *)&b) ||
        a.ri_proc_start_abstime != b.ri_proc_start_abstime) return 1;
    mach_timebase_info_data_t scale;
    mach_timebase_info(&scale);
    double seconds = (double)scale.numer / scale.denom / 1e9;
    printf(",%.6f,%.6f,%.6f\n", (end-start)/1e9,
        ((b.ri_user_time-a.ri_user_time)+(b.ri_system_time-a.ri_system_time))*seconds,
        ((b.ri_user_ptime-a.ri_user_ptime)+(b.ri_system_ptime-a.ri_system_ptime))*seconds);
    return 0;
}
