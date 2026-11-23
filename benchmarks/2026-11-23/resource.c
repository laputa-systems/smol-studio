#include <libproc.h>
#include <mach/mach_time.h>
#include <stdint.h>
#include <sys/resource.h>

/* Return process identity, total CPU nanoseconds, footprint bytes, and energy nJ. */
int read_metrics(int pid, uint64_t *out) {
    struct rusage_info_v6 info = {0};
    mach_timebase_info_data_t scale;
    if (proc_pid_rusage(pid, RUSAGE_INFO_V6, (rusage_info_t *)&info) ||
        mach_timebase_info(&scale)) {
        return -1;
    }

    out[0] = info.ri_proc_start_abstime;
    out[1] = (uint64_t)((long double)(info.ri_user_time + info.ri_system_time) *
                        scale.numer / scale.denom);
    out[2] = info.ri_phys_footprint;
    out[3] = info.ri_energy_nj;
    return 0;
}
