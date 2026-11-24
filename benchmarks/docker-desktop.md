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
python3 report.py trials.csv
```

Run the remaining commands from the same directory.

To collect new measurements, use an Apple Silicon Mac with Python 3, Xcode Command Line Tools, both desktop apps, and the Docker CLI with Compose. In `tests/benchmarks/desktop`, compile the counter reader once.

```sh
clang -O2 -dynamiclib resource.c -o metrics.dylib
```

Cache the exact image in both engines before timing. With Docker Desktop open, run the following commands. Repeat with Smol Studio open and `context=smol`.

```sh
context=desktop-linux
image=python@sha256:900229622a576409d52f7a66b24cf441415a828d7e503b0107bf56452a4e44ac
docker --context "$context" pull --platform linux/arm64 "$image"
docker --context "$context" tag "$image" smol-studio-benchmark:python-3.12-arm64
```

Before opening each app, record any detached Docker cagent processes left over from previous sessions. The sampler excludes those exact PIDs and executable paths.

```sh
export SMOL_BENCH_BASELINE="$(mktemp)"
ps -axwwo pid=,comm= | awk '$0 ~ /\/Docker.app\/Contents\/Resources\/bin\/cagent$/ {print}' > "$SMOL_BENCH_BASELINE"
```

Use AC power. Quit the other desktop and stop its container VM before switching apps. Run one app at a time, hide its window, and start each trial with zero running containers on its endpoint. Keep the same Docker CLI and Compose version for both. Run these blocks in order from the benchmark directory. The driver checks HTTP readiness and the hash, saves the samples, and removes its own Compose project.

```sh
# Docker Desktop open
python3 run_trial.py docker runs/D1

# Quit Docker Desktop and open Smol Studio
python3 run_trial.py studio runs/S1
python3 run_trial.py studio runs/S2
python3 run_trial.py studio runs/S-empty --empty

# Quit Smol Studio and open Docker Desktop
python3 run_trial.py docker runs/D2
python3 run_trial.py docker runs/D3
python3 run_trial.py docker runs/D-empty --empty

# Quit Docker Desktop and open Smol Studio
python3 run_trial.py studio runs/S3
```

Each `--empty` run waits six minutes before sampling. Summarize each app’s results separately.

```sh
python3 report.py runs/S1 runs/S2 runs/S3 runs/S-empty
python3 report.py runs/D1 runs/D2 runs/D3 runs/D-empty
```

## Workload

Both apps used Docker CLI 29.10.0 and Compose 5.7.1. The [Compose file](../tests/benchmarks/desktop/compose.yaml) starts a Python HTTP server with one CPU, 256 MiB of memory, a read-only host folder, and a published port. Each trial started with zero running containers on the tested endpoint. Studio used a fresh VM with 4 vCPUs and 4 GiB of RAM. Docker Desktop kept its existing VM settings and reported 14 CPUs and 7.65 GiB of memory. Both set the same CPU and memory limits. Studio’s guest reported that its kernel could not enforce a separate swap limit. Both engines used the same locally cached Linux ARM64 image, with identical filesystem layers and image config `sha256:0634ddd6fbc80b559647af2986d53aed536f89a8a29ea86fbf848d1e6e8c0b18`.

1. Time `docker compose up -d` through the first successful HTTP request from the host. Check that the response matches the [test file](../tests/benchmarks/desktop/site/ready).
2. Wait five seconds, then sample the app for 30 seconds with the server running and no requests.
3. Use `docker compose exec -T` to run Python inside the container. Hash a 1 MiB block of `x` bytes 8,192 times with SHA-256. Time the command and check that both engines return the same digest.
4. Run `docker compose down --volumes` after each trial. For the separate empty-app measurement, leave the app open and make no Docker API calls for six minutes, then sample for 30 seconds.

The three active trials per app ran in the order Docker, Studio, Studio, Docker, Docker, Studio. Each trial created a fresh container from a cached image with the desktop app already running. Startup includes the Compose and port-lookup commands. It excludes launching the desktop and downloading the image.

The CPU task returns `4648a8564e93a3edbb4c578fd59a8ea5a3339e72cf4246351496fbdcfdd2d767`. Run it inside the benchmark project with the following command.

```sh
docker compose exec -T web python -c 'import hashlib
h = hashlib.sha256()
block = b"x" * (1024 * 1024)
for _ in range(8192):
    h.update(block)
print(h.hexdigest())'
```

To repeat a resource window on macOS, compile the counter reader beside [sample.py](../tests/benchmarks/desktop/sample.py). Open the app, hide its window, and run the sampler with `studio` or `docker`. Use a test session without unrelated VMs from Apple’s Virtualization framework. The sampler includes that framework’s VM service in Docker Desktop’s process group.

```sh
clang -O2 -dynamiclib resource.c -o metrics.dylib
python3 sample.py studio -- sleep 30 > studio-window.csv
```

Publish the results from a completed set of trials, including the process breakdown. Use a fresh output directory to keep earlier runs.

```sh
python3 report.py --publish results runs/D1 runs/S1 runs/S2 runs/D2 runs/D3 runs/S3 runs/D-empty runs/S-empty
```

## What the numbers include

We sampled macOS process counters about twice a second. For Studio, the group included its GUI, bind-mount watcher, shared VM, and their children. For Docker Desktop, it included its GUI, Electron helpers, backend, virtualization process, Apple’s Virtual Machine Service, and their children. The sampler checked that each app’s GUI was present. The Studio bind-mount watcher is included as a separate executable row.

Memory is the median sum of the processes’ physical footprints in MiB. Shared pages and VM accounting can affect that sum. CPU is the change in user plus system CPU time divided by elapsed time, with 100% equal to one core. CPU energy is the change in macOS’s per-process `ri_energy_nj` estimate, summed in joules. Short-lived processes between samples can be missed. [macOS counter reader](../tests/benchmarks/desktop/resource.c)

The Docker networking helper `com.docker.vmnetd` ran as root throughout both apps’ trials. Its counters were inaccessible to the sampling user, so it is excluded throughout. Other host applications, including an existing OrbStack session, remained open and are outside the process totals. Detached Docker cagent processes that predated a desktop session were excluded by PID and executable. CPU energy excludes the screen and other system power use. Battery runtime was not tested.
