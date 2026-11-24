# Smol Studio vs. OrbStack on an M4 Max

We compared Smol Studio 1.0.0 and OrbStack 2.2.5 on the same 14-core M4 Max MacBook Pro with 36 GB of RAM, running macOS 26.1 on AC power. Both used Docker CLI 29.10.0, Compose 5.7.1, and the same cached ARM64 Python image. The Compose server had one CPU and 256 MiB of memory.

Kubernetes was off in both apps. Each Compose trial started with zero running containers and measured one idle HTTP server. Over 30 seconds with the server idle, Studio used 71% less estimated CPU energy than OrbStack (0.047 J versus 0.160 J). We did not measure laptop battery life. [Ten-minute comparison and how it relates to OrbStack’s own benchmarks](energy.md)

| Workload | Smol Studio 1.0.0 | OrbStack 2.2.5 |
| --- | ---: | ---: |
| Idle server, memory | 752 MiB | 1,016 MiB |
| Idle server, CPU (% of one core) | 0.96% | 1.79% |
| Idle server, estimated CPU energy over 30 seconds | 0.047 J | 0.160 J |
| Compose start to first HTTP response | 0.72 s | 0.51 s |
| Hash 8 GiB | 5.04 s | 4.66 s |
| Estimated CPU energy to hash 8 GiB | 4.64 J | 4.66 J |
| Create 1,000 named-volume files | 18.5 ms | 18.8 ms |
| Overwrite 1,000 named-volume files | 27.3 ms | 17.6 ms |
| Overwrite and fsync 100 named-volume files | 56.7 ms | 92.7 ms |
| Overwrite 1,000 host-mounted files | 319.5 ms | 84.8 ms |
| Create a host file to watcher acknowledgment | 12.2 ms | 91.2 ms |
| Edit a host file to watcher acknowledgment | 12.0 ms | 100.4 ms |
| Create a host file to watcher command exit | 59.2 ms | 22.2 ms |

## What changed with Kubernetes off?

With CoreDNS and the local-path provisioner running, OrbStack used 0.927 J of estimated CPU energy during the idle window. With Kubernetes off, it used 0.160 J. CPU use went from 13.80% to 1.79% of one core and memory went from 1,438 MiB to 1,016 MiB.

[Earlier report with Kubernetes enabled](https://github.com/smol-machines/smol-studio/blob/d33dab865c9bfb540010923e3be08d68f5069b72/benchmarks/orbstack.md) · [Kubernetes-on samples](../tests/benchmarks/orbstack/kubernetes-on/)

## How we measured

We reused the published Studio runs and tested OrbStack in a separate session on the same Mac. OrbStack's existing VM reported 14 CPUs and 15.66 GiB of memory. Studio's fresh VM had 4 CPUs and 4 GiB. We requested a hidden window for each app. The earlier runs did not record window visibility independently. The sampler includes the GUI and VM processes, and the benchmark client's CPU time is excluded. Each hash run verified the SHA-256 digest. The reported CPU energy comes from macOS per-process estimates.

The Compose rows give medians of three trials per app. Named-volume rows give medians of 18 observations across two fresh volumes. Both apps passed the cross-container sharing and persistence checks. Studio used ext4 and OrbStack used Btrfs. Host-write timings cover nine passes. Each watcher row covers twelve trials. Both apps detected all 36 changes.

[Studio resource samples and method](docker-desktop.md) · [Studio named volumes](named-volumes.md) · [Studio filesystem samples](filesystem.md) · [OrbStack trials, counters and filesystem samples](../tests/benchmarks/orbstack/kubernetes-off/)

## Reproduce

On the Mac, open OrbStack and hide its window. Use the same Docker CLI and Compose versions for both apps. If OrbStack Kubernetes is running, stop it with `orbctl stop k8s` and wait until `docker --context orbstack ps -q` is empty. From the repository root, run the following commands. The image prefix selects the public ECR mirror of the pinned Docker Library image.

```sh
export BENCH_IMAGE_PREFIX=public.ecr.aws/docker/library/
image="${BENCH_IMAGE_PREFIX}python@sha256:900229622a576409d52f7a66b24cf441415a828d7e503b0107bf56452a4e44ac"
docker --context orbstack pull --platform linux/arm64 "$image"
docker --context orbstack tag "$image" smol-studio-benchmark:python-3.12-arm64
cd tests/benchmarks/desktop
clang -O2 -dynamiclib resource.c -o metrics.dylib
python3 ../engine/named_volume_host.py orbstack > volume-1.json
python3 ../engine/filesystem_host.py orbstack > filesystem.json
python3 ../engine/named_volume_host.py orbstack > volume-2.json
for trial in O1 O2 O3; do
  python3 run_trial.py orbstack "runs/$trial"
done
python3 report.py --publish results runs/O1 runs/O2 runs/O3
```

If you stopped Kubernetes for the test, restore it with `orbctl start k8s`.
