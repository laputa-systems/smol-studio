# Container CPU limits on Apple Silicon

With a one-CPU container limit, Studio hashed 8 GiB in 4.543 s on the M4 Max. The guest recorded zero time throttled in all three runs. When a CPU budget expires, the running vCPU can renew it as soon as the next period begins.

| 8 GiB SHA-256, one-CPU limit | Guest hash | Time throttled | Complete Compose command |
| --- | ---: | ---: | ---: |
| Smol Studio 1.0.0 preview | 4.543 s | 0.000 s | 4.640 s |
| Docker Desktop 4.56.0 | 4.511 s | 0.011 s | 4.684 s |
| OrbStack 2.2.5 | 4.981 s | 0.556 s | 5.272 s |

Medians of three runs per app on the same M4 Max, on AC power. The last column times the full command, including Compose and Python startup. Studio ran its shared VM with the window closed. We stopped the other container VMs before each test. These runs used each app’s existing VM allocation. [All timed runs](results/hash.csv)

## Reproduce

We used a 14-core M4 Max with 36 GB, macOS 26.1 (25B78), Docker CLI 29.10.0 and Compose 5.7.1. The tested Studio firmware has SHA-256 `40023e9a4a0f6f5eb6860b9fbb70c7592d6a4cbc71729aa1d3563ea647479b96`. Studio uses smolvm 1.36.1 and Docker Engine 29.10.0 (4 vCPUs, 4 GiB). Docker Desktop uses Engine 29.1.3 (14 vCPUs, 7.65 GiB reported). OrbStack uses Engine 29.8.2 (14 vCPUs, 15.66 GiB reported). [Firmware build instructions](https://github.com/smol-machines/smol-studio/blob/132ccf17736db44cfb0158f8187c7da83722d872/packaging/README.md) · [Pinned workload and VM PID selection](../README.md#reproduce)

From this directory, set the Docker context and VM process ID for the active runtime. Pull the pinned image first. Each run verifies the SHA-256 digest.

```sh
export BENCH_IMAGE=public.ecr.aws/docker/library/python@sha256:900229622a576409d52f7a66b24cf441415a828d7e503b0107bf56452a4e44ac
docker --context "$ctx" pull --platform linux/arm64 "$BENCH_IMAGE"
bash ../run.sh "$ctx" "$vm_pid"
bash limits.sh "$ctx"
clang -Wall -Werror -O2 idle.c -o /tmp/studio-idle
sleep 6
/tmp/studio-idle "$vm_pid" 60
```

The full run alternates one CPU, unlimited CPU and one CPU with thread affinity. With four busy workers, Studio averaged 0.502, 1.005 and 1.961 CPU cores under limits of 0.5, 1 and 2. Each eight-second sample crossed quota boundaries. All three cgroups reported throttling under load. [CPU limit samples](results/cpu-limits.csv)

With no containers running and Kubernetes off, the Studio VM process used 0.043 J in 60.06 s (0.72 mW average) after a six-second warm-up. This sample measures CPU energy for the VM process only. [Idle samples](results/idle.csv)

## Scheduler controls

In the raw data, `fixed` identifies the tested preview and `original` identifies an earlier development build used as a control. Run each in its own app bundle and restart the VM between builds. The control and paired trials use `bash ../run.sh "$ctx" "$vm_pid" quota`.

In the control, a kernel trace caught a thread on guest CPU 2 waiting for its budget when the refill timer on CPU 0 was already 4.4 ms overdue. CPU 0 ran the callback 17.3 ms later. Studio advances the existing timer and refills the group under the scheduler’s bandwidth lock. The regular callback handles groups with waiting peers and callbacks already in progress. [Trace excerpt](results/trace.txt) · [Kernel patch](https://github.com/smol-machines/smol-studio/blob/132ccf17736db44cfb0158f8187c7da83722d872/packaging/linux-cfs-refill.patch)

We also disabled and enabled renewal on the running vCPU inside one instrumented VM. Over nine hashes per setting, median time throttled fell from 511 ms to zero and the guest hash fell from 4.941 s to 4.464 s. Other host applications were active. The slowest control took 13.3 s, including 11.4 s on CPU. All samples are included. [Paired hashes](results/paired-hash.csv) · [Four-worker CPU limits](results/paired-cpu-limits.csv)

For the instrumented idle samples, we waited five seconds after each toggle. The host compiled firmware during the first enabled sample. The uninstrumented control used the same six-second warm-up as the preview.

### Reproduce the guest trace

For the instrumented build, apply [trace.patch](trace.patch) after the tested kernel patch. In the kernel tree, run `scripts/config -e DEBUG_FS -e FTRACE -e FUNCTION_TRACER` and `make ARCH=arm64 LLVM=1 olddefconfig` before building the image. Boot a disposable Studio VM with that firmware. Inside the guest as root, remount sysfs writable and mount tracefs at `/sys/kernel/tracing`. Write `N` or `Y` to `/sys/module/kernel/parameters/smol_refill`, read it back, and clear `/sys/kernel/tracing/trace` before each block. Run three hashes per block in the order off, on, on, off, off, on. Read the trace after each block. [Tested build instructions](https://github.com/smol-machines/smol-studio/blob/132ccf17736db44cfb0158f8187c7da83722d872/packaging/README.md#rebuild-the-guest-firmware)
