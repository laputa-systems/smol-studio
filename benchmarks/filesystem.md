# Named volumes and file watching on macOS

We ran Smol Studio 0.1.0 (smolvm 1.36.1) and Docker Desktop 4.56.0 separately on a 14-core M4 Max MacBook Pro with 36 GB of memory and macOS 26.1. Both used Docker CLI 29.1.3 and the same ARM64 Python image. Smol ran first. These timings cover the installed builds.

## Small-file writes

Median time to overwrite 1,000 existing 1 KiB files. Each pass opened, truncated, wrote, and closed each file without an explicit sync. We seeded each directory once, then timed nine passes inside the container, rotating the order of the three directories.

| Where the files lived | Smol Studio | Docker Desktop |
| --- | ---: | ---: |
| Host bind mount | 259.3 ms | 230.5 ms |
| Named volume | 277.6 ms | 40.1 ms |
| Container writable layer | 24.6 ms | 40.7 ms |

Smol stores named volumes in host directories so multiple machines can mount them. Linux reported virtiofs for both the Smol named volume and the bind mount. Docker’s named volume reported ext4. Moving the same writes to the container’s writable layer cut Smol’s time from 278 ms to 25 ms. That points to the shared filesystem as the main cost for this workload. The writable layer has a different lifetime from a named volume. [Smol volume implementation](https://github.com/smol-machines/smolvm/blob/v1.36.1/src/engine/volumes.rs)

## Host file changes

Median of 12 trials per row. A Linux inotify watcher signaled readiness before each host write and matched the exact filename. All changes were observed. For the first two rows the guest acknowledged the event over an open TCP connection. A ping over that connection took 0.6 ms on Smol and 0.5 ms on Docker Desktop.

| Timed from the start of the host write | Smol Studio | Docker Desktop |
| --- | ---: | ---: |
| Create a file → watcher acknowledgment | 68.8 ms | 12.2 ms |
| Edit an existing file → watcher acknowledgment | 112.1 ms | 12.0 ms |
| Create a file → watcher command exits | 87.8 ms | 28.7 ms |

The older M1 result of 224.7 ms included command exit. On the M4 Max the gap persisted with that step removed. Smol detects changes on macOS and forwards them to a guest agent, which signals the Linux watcher. These timings cover that whole path. Identifying the slow step requires timestamps at host event receipt and guest delivery. [Smol watcher implementation](https://github.com/smol-machines/smolvm/blob/v1.36.1/src/agent/fsnotify_watch.rs)

## Reproduce

Use a checkout under a host directory shared with both apps, Python 3 on the host, and Docker CLI on your path. Start Smol Studio and run the first command. Quit Studio, start Docker Desktop, and run the second. The probe creates and removes its own container, named volume, and temporary host directory.

```sh
python3 tests/benchmarks/engine/filesystem_host.py smol
python3 tests/benchmarks/engine/filesystem_host.py desktop-linux
```

Each run prints individual timings in milliseconds and the guest filesystem types. [Smol samples](../tests/benchmarks/engine/filesystem-smol.json) · [Docker Desktop samples](../tests/benchmarks/engine/filesystem-docker.json) · [Guest probe](../tests/benchmarks/engine/filesystem_guest.py) · [Host runner](../tests/benchmarks/engine/filesystem_host.py)
