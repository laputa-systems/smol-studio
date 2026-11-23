# Smol Studio vs. Docker Desktop on an M4 Max

We tested the installed Apple Silicon builds of Smol Studio 0.1.0 (smolvm 1.36.1) and Docker Desktop 4.56.0 (214940) on November 23, 2026. The host was a 14-core M4 Max MacBook Pro with 36 GB of memory, running macOS 26.1 on AC power. We ran one desktop app at a time and kept its window hidden, as when working from a terminal.

## Results

Medians and ranges across three trials per app. Startup begins with the desktop app running.

| Metric | Smol Studio | Docker Desktop |
| --- | ---: | ---: |
| Memory with the server idle | 210 MiB (203–210) | 1,899 MiB (1,891–2,062) |
| CPU with the server idle | 0.45% (0.44–0.50) | 9.40% (7.53–22.62) |
| Start container and serve first request | 0.64 s (0.61–1.51) | 0.62 s (0.60–1.13) |
| Hash 8 GiB | 4.59 s (4.59–4.61) | 4.65 s (4.62–4.66) |
| CPU energy to hash 8 GiB | 4.58 J (4.57–4.59) | 4.72 J (4.72–4.74) |
| CPU energy during the 30-second idle-server window | 0.010 J (0.009–0.011) | 1.211 J (0.342–4.471) |

With all containers removed, we also took one 30-second sample per app after six minutes of inactivity.

| Empty desktop | Smol Studio | Docker Desktop |
| --- | ---: | ---: |
| Memory | 49.7 MiB | 1,879.9 MiB |
| CPU | 0.002% | 5.811% |
| CPU energy | 0.00004 J | 1.14764 J |

The empty Studio sample contained only the GUI. Docker Desktop’s VM service was still present in its empty sample. The test did not establish why it stayed active.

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

Use AC power. Run one app at a time, hide its window, and start each trial with zero running containers on its endpoint. Keep the same Docker CLI and Compose version for both. Run these blocks in order from the benchmark directory. The driver checks HTTP readiness and the hash, saves the samples, and removes its own Compose project.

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

Both apps used Docker CLI 29.10.0 and Compose 5.7.1. The [Compose file](../tests/benchmarks/desktop/compose.yaml) starts a Python HTTP server with one CPU, 256 MiB of memory, a read-only host folder, and a published port. Each trial started with zero running containers on the tested endpoint. We retained the installations’ existing caches and engine-wide settings. Both engines used the same locally cached Linux ARM64 image, with identical filesystem layers and image config `sha256:0634ddd6fbc80b559647af2986d53aed536f89a8a29ea86fbf848d1e6e8c0b18`.

1. Time `docker compose up -d` through the first successful HTTP request from the host. Check that the response matches the [test file](../tests/benchmarks/desktop/site/ready).
2. Wait five seconds, then sample the app for 30 seconds with the server running and no requests.
3. Use `docker compose exec -T` to run Python inside the container. Hash a 1 MiB block of `x` bytes 8,192 times with SHA-256. Time the command and check that both engines return the same digest.
4. Run `docker compose down --volumes` after each trial. For the separate empty-app measurement, leave the app open and make no Docker API calls for six minutes, then sample for 30 seconds.

The three trials per app ran in the order Docker, Studio, Studio, Docker, Docker, Studio. Each trial created a fresh container from a cached image with the desktop app already running. Startup includes the Compose and port-lookup commands. It excludes launching the desktop and downloading the image.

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

## What the numbers include

We sampled macOS process counters about twice a second. For Studio, the group included its GUI, engine, supervisor, guest VM, and their children. For Docker Desktop, it included its GUI, Electron helpers, backend, virtualization process, Apple’s Virtual Machine Service, and their children. The sampler checked that each app’s GUI was present. The installed Studio engine and the socket-activated copy had identical binary hashes.

Memory is the median sum of the processes’ physical footprints in MiB. Shared pages and VM accounting can affect that sum. CPU is the change in user plus system CPU time divided by elapsed time, with 100% equal to one core. CPU energy is the change in macOS’s per-process `ri_energy_nj` estimate, summed in joules. Short-lived processes between samples can be missed. [macOS counter reader](../tests/benchmarks/desktop/resource.c)

The Docker networking helper `com.docker.vmnetd` ran as root throughout both apps’ trials. Its counters were inaccessible to the sampling user, so it is excluded throughout. Other host applications, including an existing OrbStack session, remained open and are outside the process totals. These numbers describe the installed versions on this laptop. CPU energy excludes the screen and other system power use. Battery runtime was not tested.
