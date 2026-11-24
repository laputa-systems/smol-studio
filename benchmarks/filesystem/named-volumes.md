# Docker named volumes on the M4 Max

Each runtime ran the same ARM64 container image with a fresh Docker named volume mounted at `/data`, a one-CPU limit, and a 256 MiB memory limit per container. We timed file operations inside the container. Every file held 1 KiB. The host was a 14-core M4 Max MacBook Pro with 36 GB of memory and macOS 26.1.

## Desktop comparison

|  | Smol Studio 1.0.0 | Docker Desktop 4.56.0 | OrbStack 2.2.5 |
| --- | ---: | ---: | ---: |
| Create 1,000 files | 18.5 ms | 21.3 ms | 18.8 ms |
| Overwrite 1,000 files | 27.3 ms | 27.1 ms | 17.6 ms |
| Overwrite and fsync each of 100 files | 56.7 ms | 74.3 ms | 92.7 ms |

Studio and Docker Desktop stored their volumes on ext4. OrbStack used Btrfs. We tested two fresh volumes per app, with nine timed passes per operation on each volume. In every session a second container verified the data and wrote a marker. Replacement containers verified both after the originals were removed. [Individual timings and checks](named-volumes-shared-vm.json)

[OrbStack volume 1](orbstack/kubernetes-off/volume-1.json) · [OrbStack volume 2](orbstack/kubernetes-off/volume-2.json)

## Earlier builds and storage experiment

| Named-volume workload | Smol Studio 0.1.0 | Docker Desktop 4.56.0 | smolvm 1.37.0 engine | Docker in a Smol VM |
| --- | ---: | ---: | ---: | ---: |
| Create 1,000 files | 304.2 ms | 21.8 ms | 285.7 ms | 18.4 ms |
| Overwrite 1,000 files | 260.8 ms | 26.2 ms | 255.7 ms | 38.7 ms |
| Overwrite and fsync each of 100 files | 32.4 ms | 63.6 ms | 33.2 ms | 47.9 ms |

The first two columns use the installed desktop apps. The remaining columns show two ways to run containers with smolvm 1.37.0. Its standard engine runs each container in its own VM and shares named volumes through virtiofs. The experiment ran Docker Engine 29.1.3 inside a single Smol Linux VM, the same Docker Engine version shipped with the tested Docker Desktop. Both Docker engines reported ext4 at the volume mount. In that experiment containers share one Linux kernel. This was a standalone Docker context. Studio subsequently adopted the shared-VM design for new macOS and Linux container workspaces.

Each value is the median of 18 observations across two fresh volumes. The first six completed sessions ran in the order shared VM, Docker Desktop, Studio, Studio, Docker Desktop, shared VM. We ran the two standard 1.37.0 engine sessions last. One Studio session lost its engine connection before returning any measurements and was rerun. Each session included one untimed pass, then rotated the order of the three operations. The create test used an empty directory each time. The overwrite tests truncated existing files and wrote new contents. Only the last row explicitly flushed each file to disk. Host power-loss durability was outside the test.

Two running containers mounted the same named volume. The second verified every file and wrote a marker for the first to read. After removing both containers, replacement containers verified the contents and marker. A separate marker on the experimental ext4 volume also survived a full stop and start of the Smol VM.

[Raw trials](named-volumes.csv) · [Host runner](named-volume.sh) · [Guest workload](named_volume_guest.py)

## Reproduce

Run the OrbStack trial with Kubernetes off. If you stop it with `orbctl stop k8s`, restore it afterward with `orbctl start k8s`.

Run one desktop app at a time. Start the app, run the corresponding command, then quit it before starting the other. Repeat with fresh volumes in reverse order. The runner creates and removes its containers and volume.

```sh
bash benchmarks/filesystem/named-volume.sh smol
bash benchmarks/filesystem/named-volume.sh desktop-linux
BENCH_IMAGE_PREFIX=public.ecr.aws/docker/library/ bash benchmarks/filesystem/named-volume.sh orbstack
```

For the shared-VM experiment, create a separate machine and Docker context. Use a new name for both. Docker’s data directories live on that machine’s persistent Linux disk. After starting the machine, wait for the guest Docker daemon to answer `docker info` on its context before running the probe.

```sh
smolvm machine create --name volume-lab --cpus 2 --mem 2048 --storage 12 \
  --net --net-backend virtio-net --docker-socket --image docker:29.1.3-dind \
  -v /var/lib/docker -v /var/lib/containerd
smolvm machine start --name volume-lab
docker context create volume-lab \
  --docker "host=unix://$(smolvm machine data-dir --name volume-lab)/docker.sock"
docker --context volume-lab info
bash benchmarks/filesystem/named-volume.sh volume-lab
smolvm machine stop --name volume-lab
```

For the standard 1.37.0 engine, launch the release binary with a short, separate state directory and Docker socket. Create a temporary Docker context for that socket, then pass its name to the same host runner. [Engine setup](file-watching.md#reproduce)
