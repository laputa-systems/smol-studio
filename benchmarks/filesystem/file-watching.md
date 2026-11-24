# Named volumes and file watching on macOS

## Desktop comparison

We tested the three desktop apps on the M4 Max. Each app used the same image, host directory layout and file sizes. The write rows cover nine passes per directory. Each watcher row covers twelve host edits or creates, timed after the guest reported ready. Studio and Docker Desktop used ext4 for the named volume. OrbStack used Btrfs. Each watcher received all 36 changes. Timing the command exit adds Docker CLI and exec overhead to delivery time.

|  | Smol Studio 1.0.0 | Docker Desktop 4.56.0 | OrbStack 2.2.5 |
| --- | ---: | ---: | ---: |
| Overwrite 1,000 host-mounted files | 319.5 ms | 242.4 ms | 84.8 ms |
| Overwrite 1,000 named-volume files | 27.1 ms | 41.8 ms | 17.8 ms |
| Overwrite 1,000 container-layer files | 27.6 ms | 44.0 ms | 18.6 ms |
| Create a host file → watcher acknowledgment | 12.2 ms | 12.2 ms | 91.2 ms |
| Edit a host file → watcher acknowledgment | 12.0 ms | 12.3 ms | 100.4 ms |
| Create a host file → watcher command exits | 59.2 ms | 25.1 ms | 22.2 ms |

[Studio samples](filesystem-shared-vm-studio.json) · [Docker Desktop samples](filesystem-shared-vm-docker-desktop.json)

[OrbStack file timings](orbstack/kubernetes-off/filesystem.json)

## Earlier per-container VM results

We ran Smol Studio 0.1.0 (smolvm 1.36.1) and Docker Desktop 4.56.0 separately on a 14-core M4 Max MacBook Pro with 36 GB of memory and macOS 26.1. Both used Docker CLI 29.1.3 and the same ARM64 container image. Smol ran first. These timings cover the installed builds.

### Small-file writes

Median time to overwrite 1,000 existing 1 KiB files. Each pass opened, truncated, wrote, and closed each file without an explicit sync. We seeded each directory once, then timed nine passes inside the container, rotating the order of the three directories.

| Where the files lived | Smol Studio | Docker Desktop |
| --- | ---: | ---: |
| Host bind mount | 259.3 ms | 230.5 ms |
| Named volume | 277.6 ms | 40.1 ms |
| Container writable layer | 24.6 ms | 40.7 ms |

Studio 0.1.0 stored named volumes in host directories so multiple machines can mount them. Linux reported virtiofs for both the Smol named volume and the bind mount. Docker’s named volume reported ext4. Moving the same writes to the container’s writable layer cut Smol’s time from 278 ms to 25 ms. That points to the shared filesystem as the main cost for this workload. The writable layer has a different lifetime from a named volume. [Smol volume implementation](https://github.com/smol-machines/smolvm/blob/v1.36.1/src/engine/volumes.rs)

### Host file changes

Median of 12 trials per row. A Linux inotify watcher signaled readiness before each host write and matched the exact filename. All changes were observed. For the first two rows the guest acknowledged the event over an open TCP connection. A ping over that connection took 0.6 ms on Smol and 0.5 ms on Docker Desktop.

| Timed from the start of the host write | Smol Studio | Docker Desktop |
| --- | ---: | ---: |
| Create a file → watcher acknowledgment | 68.8 ms | 12.2 ms |
| Edit an existing file → watcher acknowledgment | 112.1 ms | 12.0 ms |
| Create a file → watcher command exits | 87.8 ms | 28.7 ms |

The older M1 result of 224.7 ms included command exit. On the M4 Max the gap persisted with that step removed. Smol detects changes on macOS and forwards them to a guest agent, which signals the Linux watcher. These timings cover that whole path. Identifying the slow step requires timestamps at host event receipt and guest delivery. [Smol watcher implementation](https://github.com/smol-machines/smolvm/blob/v1.36.1/src/agent/fsnotify_watch.rs)

## What changed in smolvm 1.37.0?

On the same M4 Max, we ran Studio’s bundled 1.36.1 engine and the released ARM64 1.37.0 engine in the foreground with separate state directories and Docker sockets. The desktop apps were closed. We ran 1.37.0 first, then 1.36.1, and repeated in reverse order. Each number is the median of 18 write trials or 24 watcher trials. [Individual trials](filesystem-engine-versions.csv)

| Workload | smolvm 1.36.1 | smolvm 1.37.0 |
| --- | ---: | ---: |
| Overwrite 1,000 files on a named volume | 277.8 ms | 274.3 ms |
| Overwrite 1,000 files inside the container | 26.2 ms | 25.8 ms |
| Create a host file → watcher acknowledgment | 78.6 ms | 70.3 ms |
| Edit an existing host file → watcher acknowledgment | 109.6 ms | 109.9 ms |

Two parts of the engine warrant a closer look.

- **Named-volume storage.** A separate 1.37.0 probe opened, wrote, and closed 1,000 existing files on a named volume. Adding only the truncate flag increased the median from 73.1 ms to 181.8 ms. Profile the truncate and metadata requests across virtiofs. The larger opportunity is Linux-backed storage for named volumes, provided data survives container removal and multiple containers can safely share it. [Probe](truncate_probe.py) · [Samples](filesystem-truncate-1.37.0.json)
- **File watching.** The host queue waits 25 ms to collect ordinary path changes before forwarding them. Test sending the first change immediately and batching subsequent changes during a burst. Measure host event receipt, queue exit, and guest acknowledgment separately. Check rename handling, missed events, and idle CPU alongside latency. [Queue implementation](https://github.com/smol-machines/smolvm/blob/v1.37.0/src/agent/fsnotify_watch/queue.rs#L99-L115)

## Reproduce

Run the OrbStack trial with Kubernetes off. If you stop it with `orbctl stop k8s`, restore it afterward with `orbctl start k8s`.

Use a checkout under a host directory shared with both apps, Bash, jq, and the Docker CLI on your path. Start Smol Studio and run the first command. Quit Studio, start Docker Desktop, and run the second. The probe creates and removes its own container, named volume, and temporary host directory.

```sh
bash benchmarks/filesystem/filesystem.sh smol
bash benchmarks/filesystem/filesystem.sh desktop-linux
BENCH_IMAGE_PREFIX=public.ecr.aws/docker/library/ bash benchmarks/filesystem/filesystem.sh orbstack
```

Each run prints individual timings in milliseconds and the guest filesystem types. [Smol samples](filesystem-smol.json) · [Docker Desktop samples](filesystem-docker.json) · [Guest probe](filesystem_guest.py) · [Host runner](filesystem.sh)

For the engine version comparison, launch each binary with `smolvm --state-dir "$state" engine serve --socket "$socket"`, using a short, separate state path and socket for each version. Point a temporary Docker context at that socket and pass its name to `filesystem.sh`. For the truncate test, use the same pinned image as the host runner, mount an empty volume at `/vol`, and run the [truncate probe](truncate_probe.py) inside the container.
