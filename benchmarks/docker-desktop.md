# Smol Studio vs. Docker Desktop on an M4 Max

We built Smol Studio 1.0.0 in release mode with its shared container VM (smolvm 1.36.1, Docker Engine 29.10.0) and ran it against Docker Desktop 4.56.0 (214940, Engine 29.1.3). The host was a 14-core M4 Max MacBook Pro with 36 GB of memory, running macOS 26.1 on AC power. We tested one desktop at a time and requested a hidden window. This earlier test did not independently record on-screen window visibility.

[Earlier Studio 0.1.0 measurements and samples](https://github.com/smol-machines/smol-studio/blob/b740d8bf8982fcb3a1e0174068591eca8449c237/benchmarks/docker-desktop.md)

## Results

With the Compose server idle for 30 seconds, macOS estimated 0.047 J of CPU energy for Studio and 0.975 J for Docker Desktop. The 95% difference amounts to about 31 mW during this 30-second sample, which began five seconds after startup. The VM allocations also differed. [Ten-minute energy comparison with matched VM allocations](energy.md)

The table gives medians and ranges across three trials per app. Startup begins with the desktop app running.

|  | Smol Studio 1.0.0 | Docker Desktop 4.56.0 |
| --- | ---: | ---: |
| Memory with the server idle | 752 MiB (567–794) | 1,946 MiB (1,878–2,014) |
| CPU with the server idle | 0.96% (0.92–1.55) | 5.22% (4.59–12.88) |
| Start container and serve first request | 0.72 s (0.63–1.00) | 0.79 s (0.70–0.85) |
| Hash 8 GiB | 5.04 s (4.56–5.22) | 4.85 s (4.62–4.87) |
| CPU energy to hash 8 GiB | 4.64 J (4.59–4.65) | 4.72 J (4.66–4.75) |
| CPU energy with the server idle for 30 seconds | 0.047 J (0.044–0.066) | 0.975 J (0.968–3.264) |

With no containers running, we also took one 30-second sample per app after six minutes of inactivity.

| Empty desktop | Smol Studio 1.0.0 | Docker Desktop 4.56.0 |
| --- | ---: | ---: |
| Memory | 597.2 MiB | 1,916.8 MiB |
| CPU | 0.872% | 6.068% |
| CPU energy | 0.04363 J | 1.15100 J |

Both apps kept their VM running after the last container exited.

[Trial results](../tests/benchmarks/desktop/trials.csv) · [Sampled counters](../tests/benchmarks/desktop/samples.csv) · [Process breakdown](../tests/benchmarks/desktop/processes.csv)

## Reproduce the comparison

Recompute the published medians from the repository root.

```sh
cd tests/benchmarks/desktop
bash report.sh trials.csv
```

Keep the checkout under your home directory so the Studio VM can mount the test site. Run the remaining commands from the same directory.

To collect new measurements, use an Apple Silicon Mac with Xcode Command Line Tools, jq, both desktop apps, and the Docker CLI with Compose. The Bash runner reads the monotonic clock with macOS’s built-in Perl. Compile the macOS sampler once.

```sh
clang -O2 -fobjc-arc -framework Foundation ../energy/sample.m resource.c -o sample
```

Cache the exact image in both engines before timing. With Docker Desktop open, run the following commands. Repeat with Smol Studio open, passing `smol` as the context.

```sh
bash cache-image.sh desktop-linux
```

Before opening each app, record any detached Docker cagent processes left over from previous sessions. The sampler excludes those exact PIDs and executable paths.

```sh
export SMOL_BENCH_BASELINE="$(mktemp)"
ps -axwwo pid=,comm= | awk '$0 ~ /\/Docker.app\/Contents\/Resources\/bin\/cagent$/ {print}' > "$SMOL_BENCH_BASELINE"
```

Use AC power. Quit the other desktop and stop its container VM before switching apps. Run one app at a time, hide its window, and start each trial with zero running containers on its endpoint. Keep the same Docker CLI and Compose version for both. Run these blocks in order from the benchmark directory. The driver checks HTTP readiness and the hash, saves the samples, and removes its own Compose project.

```sh
# Docker Desktop open
bash run-trial.sh docker runs/D1

# Quit Docker Desktop and open Smol Studio
bash run-trial.sh studio runs/S1
bash run-trial.sh studio runs/S2
bash run-trial.sh studio runs/S-empty --empty

# Quit Smol Studio and open Docker Desktop
bash run-trial.sh docker runs/D2
bash run-trial.sh docker runs/D3
bash run-trial.sh docker runs/D-empty --empty

# Quit Docker Desktop and open Smol Studio
bash run-trial.sh studio runs/S3
```

Each `--empty` run waits six minutes before sampling. Summarize each app’s results separately.

```sh
bash report.sh runs/S1 runs/S2 runs/S3 runs/S-empty
bash report.sh runs/D1 runs/D2 runs/D3 runs/D-empty
```

## Workload

Both apps used Docker CLI 29.10.0 and Compose 5.7.1. The [Compose file](../tests/benchmarks/desktop/compose.yaml) starts an HTTP server with one CPU, 256 MiB of memory, a read-only host folder, and a published port. Each trial started with zero running containers on the tested endpoint. Studio used a fresh VM with 4 vCPUs and 4 GiB of RAM. Docker Desktop kept its existing VM settings and reported 14 CPUs and 7.65 GiB of memory. Both set the same CPU and memory limits. Studio’s guest reported that its kernel could not enforce a separate swap limit. Both engines used the same locally cached Linux ARM64 image, with identical filesystem layers and image config `sha256:0634ddd6fbc80b559647af2986d53aed536f89a8a29ea86fbf848d1e6e8c0b18`.

1. Time `docker compose up -d` through the first successful HTTP request from the host. Check that the response matches the [test file](../tests/benchmarks/desktop/site/ready).
2. Wait five seconds, then sample the app for 30 seconds with the server running and no requests.
3. Inside the container, hash a 1 MiB block of `x` bytes 8,192 times with SHA-256. Time the command and check that both engines return the same digest.
4. Run `docker compose down --volumes` after each trial. For the separate empty-app measurement, leave the app open and make no Docker API calls for six minutes, then sample for 30 seconds.

The three active trials per app ran in the order Docker, Studio, Studio, Docker, Docker, Studio. Each trial created a fresh container from a cached image with the desktop app already running. Startup includes the Compose and port-lookup commands. It excludes launching the desktop and downloading the image.

The trial runner verifies the 8 GiB hash against `4648a8564e93a3edbb4c578fd59a8ea5a3339e72cf4246351496fbdcfdd2d767`. The HTTP server and hash run inside the pinned container. [Trial runner](../tests/benchmarks/desktop/run-trial.sh)

To repeat just the resource window, open the desktop and hide its window. Use a session without unrelated Apple Virtualization VMs. The sampler counts the Apple VM service with Docker Desktop.

```sh
./sample studio -- studio-window.csv studio-processes.csv sleep 30
```

Publish the results from a completed set of trials, including the process breakdown. Use a fresh output directory to keep earlier runs.

```sh
bash report.sh --publish results runs/D1 runs/S1 runs/S2 runs/D2 runs/D3 runs/S3 runs/D-empty runs/S-empty
```

## What the numbers include

We sampled macOS process counters about twice a second. For Studio, the group included its GUI, bind-mount watcher, shared VM, and their children. For Docker Desktop, it included its GUI, Electron helpers, backend, virtualization process, Apple’s Virtual Machine Service, and their children. The sampler checked that each app’s GUI was present. The Studio bind-mount watcher is included as a separate executable row.

Memory is the median sum of the processes’ physical footprints in MiB. Shared pages and VM accounting can affect that sum. CPU is the change in user plus system CPU time divided by elapsed time, with 100% equal to one core. CPU energy is the change in macOS’s per-process `ri_energy_nj` estimate, summed in joules. Short-lived processes between samples can be missed. [macOS counter reader](../tests/benchmarks/desktop/resource.c)

The Docker networking helper `com.docker.vmnetd` ran as root throughout both apps’ trials. Its counters were inaccessible to the sampling user, so it is excluded throughout. Other host applications, including an existing OrbStack session, remained open and are outside the process totals. Detached Docker cagent processes that predated a desktop session were excluded by PID and executable. CPU energy excludes the screen and other system power use. Battery runtime was not tested.
