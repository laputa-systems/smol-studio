# Why the one-CPU limit affects the 8 GiB hash

The original Studio 1.0.0 preview on the M4 Max spent a median of 310 ms waiting for Linux to let its container run again. Docker Desktop spent 4 ms and OrbStack spent 442 ms. Removing the CPU limit brought the three hash times within 0.04 s. Each hash used a single thread throughout.

| Runtime | Hash with one-CPU limit | Time throttled during hash | Hash without limit | Complete Compose command with limit |
| --- | ---: | ---: | ---: | ---: |
| Smol Studio | 4.710 s | 0.310 s | 4.422 s | 4.793 s |
| Docker Desktop | 4.442 s | 0.004 s | 4.453 s | 4.582 s |
| OrbStack | 4.946 s | 0.442 s | 4.459 s | 5.031 s |

Each cell is the median of three runs. We alternated conditions in the same running container. The two hash columns measure the guest loop. The last column includes Compose, Python startup and exit. The [original chart](../README.md#results) recorded the whole command and sampled desktop processes. It has no guest throttle counters. OrbStack finished ahead of Studio in that session and behind it in this one. [Studio samples](results/studio-full.csv) · [Docker Desktop samples](results/docker-full.csv) · [OrbStack samples](results/orb-full.csv)

The Studio preview on Apple Silicon renews an overdue CPU budget on the active vCPU. [Fix, comparison and CPU-limit tests](refill/README.md)

## Where the time went

- **The guest scheduler suspended the hash.** With the one-CPU quota, Studio’s three runs spent 213, 310 and 347 ms waiting on the guest run queue. The cgroup reported throttling within 1 ms of each wait. The thread recorded zero CPU migrations. Pinning it to one guest CPU still produced waits up to 665 ms. With the quota removed, all three waits were under 0.3 ms. [Studio samples](results/studio-full.csv)
- **The refill interval matters.** Linux normally gives this container 100 ms of CPU time per 100 ms period. After a VM restart, we varied the period while keeping the allowance at exactly one CPU. At 10, 100 and 1,000 ms, the median hash took 7.377, 4.452 and 4.486 s. The corresponding throttle times were 2.927, 0.041 and 0.010 s. The 100 ms result also shows how much throttling can vary between sessions. [Period trials](results/studio-periods.csv) · [Linux CPU bandwidth control](https://docs.kernel.org/scheduler/sched-bwc.html)
- **Idle guest CPUs woke late.** In a separate test without a CPU quota, a thread slept for 1, 5 or 10 ms. With its guest CPU otherwise idle, Studio woke a median of 5.44 ms past the requested time and up to 35.33 ms late. With a low-priority busy loop on the same guest CPU, the median fell to 0.06 ms. Docker Desktop’s idle and busy medians were 1.45 and 1.00 ms. OrbStack’s were 4.09 and 0.06 ms. This points to idle timer delivery as a candidate for late quota refills. A later guest trace captured the delayed refill callback. [Trace and fix](refill/README.md) [Studio](results/studio-wakeup.csv) · [Docker Desktop](results/docker-wakeup.csv) · [OrbStack](results/orb-wakeup.csv)
- **SHA-256 acceleration works.** On the verified Studio shared VM, the same image hashed 1 GiB in 0.593 s. Masking OpenSSL’s ARM SHA-256 capability raised that to 3.038 s. Both paths produced the same digest. [Capability test](results/studio-sha.csv)

## Reproduce

Use an Apple Silicon Mac on AC power. This run used a 14-core M4 Max with 36 GB and macOS 26.1 (25B78), Docker CLI 29.10.0 and Compose 5.7.1. We ran the three desktop benchmarks sequentially, stopping each tested VM before switching. The Mac had other desktop applications open. Docker Desktop also started an existing registry container. The order was Studio, Docker Desktop, OrbStack, then Studio after a restart. OrbStack Kubernetes was off. We kept each VM’s original allocation and changed the quota inside the same VM for each comparison.

| Desktop | Engine | Guest kernel | VM allocation |
| --- | --- | --- | --- |
| Studio 1.0.0 preview, smolvm 1.36.1 | 29.10.0 | 6.18.60 | 4 vCPUs, 4 GiB |
| Docker Desktop 4.56.0 | 29.1.3 | 6.12.54-linuxkit | 14 vCPUs, 7.65 GiB reported |
| OrbStack 2.2.5 | 29.8.2 | 7.2.12-orbstack-00394-gbecdd6130068 | 14 vCPUs, 15.66 GiB reported |

From this directory, set the context and PID for the engine under test. For Studio, use the context created by that Studio installation and the PID of its shared VM’s `smolvm-bin` process. For Docker Desktop use the `com.apple.Virtualization.VirtualMachine` process. For OrbStack use `OrbStack Helper`. Check the engine version, CPU count and socket before timing.

```sh
ctx=smol
docker context inspect "$ctx" --format '{{.Endpoints.docker.Host}}'
docker --context "$ctx" info --format '{{.ServerVersion}} {{.NCPU}} {{.KernelVersion}}'
ps -axo pid,comm | grep -E 'smolvm-bin|Virtualization.VirtualMachine|OrbStack Helper'
export BENCH_IMAGE=public.ecr.aws/docker/library/python@sha256:900229622a576409d52f7a66b24cf441415a828d7e503b0107bf56452a4e44ac
docker --context "$ctx" pull --platform linux/arm64 "$BENCH_IMAGE"
vm_pid=12345  # replace with the verified VM process PID
bash run.sh "$ctx" "$vm_pid" > hash.csv
bash wakeup.sh "$ctx" > wakeup.csv
```

Repeat for each engine. On Studio, restart the VM, look up its new PID and run `bash run.sh "$ctx" "$vm_pid" periods` for the refill experiment. Run `bash sha.sh "$ctx"` for the OpenSSL check. The hash driver verifies the 8 GiB digest. A migration count of −1 means the guest did not expose that counter. [Timing helper](measure.c) · [Initial Studio pilot](results/studio-pilot.csv)
