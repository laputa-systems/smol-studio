# Smol Studio vs. OrbStack on an M4 Max

We compared Smol Studio 1.0.0 and OrbStack 2.2.5 on the same 14-core M4 Max MacBook Pro with 36 GB of RAM, running macOS 26.1 on AC power. Both used Docker CLI 29.10.0, Compose 5.7.1, and the same cached ARM64 Python image. The Compose server had one CPU and 256 MiB of memory.

**OrbStack had Kubernetes running.** Its two system pods (CoreDNS and the local-path provisioner) accounted for four background containers. Studio's shared VM had Kubernetes off. The idle rows show what each installation used during the test. A comparison of the runtimes' idle efficiency requires matching Kubernetes settings. Battery life was not measured.

| Workload | Smol Studio 1.0.0 | OrbStack 2.2.5 |
| --- | ---: | ---: |
| Idle server, memory | 752 MiB | 1,438 MiB |
| Idle server, CPU (% of one core) | 0.96% | 13.80% |
| Idle server, estimated CPU energy over 30 seconds | 0.047 J | 0.927 J |
| Compose start to first HTTP response | 0.72 s | 0.60 s |
| Hash 8 GiB | 5.04 s | 4.68 s |
| Estimated CPU energy to hash 8 GiB | 4.64 J | 4.87 J |
| Create 1,000 named-volume files | 18.5 ms | 19.1 ms |
| Overwrite 1,000 named-volume files | 27.3 ms | 19.6 ms |
| Overwrite and fsync 100 named-volume files | 56.7 ms | 66.1 ms |
| Overwrite 1,000 host-mounted files | 319.5 ms | 88.9 ms |
| Create a host file to watcher acknowledgment | 12.2 ms | 92.1 ms |
| Edit a host file to watcher acknowledgment | 12.0 ms | 99.9 ms |
| Create a host file to watcher command exit | 59.2 ms | 20.5 ms |

## How we measured

We reused the published Studio runs and tested OrbStack in a separate session on the same Mac. OrbStack's existing VM reported 14 CPUs and 15.66 GiB of memory. Studio's fresh VM had 4 CPUs and 4 GiB. We kept each app's window hidden. The sampler includes the GUI and VM processes, and the benchmark client's CPU time is excluded. Each hash run verified the SHA-256 digest. The reported CPU energy comes from macOS per-process estimates.

The Compose rows give medians of three trials per app. Named-volume rows give medians of 18 observations across two fresh volumes. Both apps passed the cross-container sharing and persistence checks. Studio used ext4 and OrbStack used Btrfs. Host-write timings cover nine passes. Each watcher row covers twelve trials. Both apps detected all 36 changes.

[Studio resource samples and method](docker-desktop.md) · [Studio named volumes](named-volumes.md) · [Studio filesystem samples](filesystem.md) · [OrbStack trials, counters and filesystem samples](../tests/benchmarks/orbstack/)

## Reproduce

On the Mac, open OrbStack and hide its window. Use the same Docker CLI and Compose versions for both apps. From the repository root, run the following commands. The image prefix selects the public ECR mirror of the pinned Docker Library image.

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
  python3 run_trial.py orbstack "runs/$trial" --background-containers 4
done
python3 report.py --publish results runs/O1 runs/O2 runs/O3
```

The four-container setting reproduces this session. For a clean idle comparison, use zero background containers on both runtimes and omit that flag.
