# Idle power with PostgreSQL and PostgREST

We ran PostgreSQL and PostgREST in each desktop app and measured CPU energy while the API waited for requests. The host was a 14-core M4 Max MacBook Pro with 36 GB of memory, running macOS 26.1 on AC power. Each VM had 14 vCPUs and 8 GiB. Each container had a limit of one CPU and 256 MiB.

## Results

| App | Run 1 energy | Run 1 mean power | Run 2 energy | Run 2 mean power |
| --- | ---: | ---: | ---: | ---: |
| Smol Studio | 0.99 J | 1.65 mW | 1.20 J | 2.00 mW |
| Docker Desktop | 21.20 J | 35.33 mW | 20.00 J | 33.32 mW |
| OrbStack | 2.54 J | 4.22 mW | 2.35 J | 3.92 mW |

The original Docker Desktop trial (D1) averaged 43.10 mW. Window visibility was not recorded during that run. Studio’s original repeat (S2) averaged 2.11 mW with its window observed on screen. Both are included in the raw data. The table uses S1/S3, D2/D3 and O1/O2, where the app was observed hidden or had no on-screen window during measurement. [Trial timing](../tests/benchmarks/energy/results/windows.csv) · [Window observations](../tests/benchmarks/energy/results/visibility.csv)

Host checks recorded AC power throughout. The reported thermal states were nominal. [All eight runs](../tests/benchmarks/energy/results/trials.csv) · [Raw samples and per-process breakdowns](../tests/benchmarks/energy/results/) · [Host conditions](../tests/benchmarks/energy/results/host.csv)

Mean power in milliwatts is estimated joules × 1,000 divided by elapsed seconds. Each column pair represents a fresh launch. The five-second samples within a run share the same VM. With two comparable runs per app on one Mac, we report the individual values.

## What ran

- **Smol Studio 1.0.0** used smolvm 1.36.1 and Docker Engine 29.10.0. We increased the disposable Studio VM from its default 4 vCPUs and 4 GiB for this comparison.
- **Docker Desktop 4.56.0** used Docker Engine 29.1.3. We used the installed build and its existing VM settings. Docker has since shipped newer builds, so this comparison applies specifically to 4.56.0. [Docker Desktop release notes](https://docs.docker.com/desktop/release-notes/)
- **OrbStack 2.2.5** used Docker Engine 29.8.2. We temporarily lowered its memory limit from 16 GiB to 8 GiB. Kubernetes was off in all three apps.

Each trial started with zero running containers and a new database volume. The same Docker CLI 29.10.0 and Compose 5.7.1 started the same ARM64 PostgreSQL 16.16 and PostgREST 12.2.12 images from local storage. The runner verified the image configuration hash, seeded 10,000 rows with a primary key, and checked a known row through the published HTTP API. The database stayed on the VM's Linux volume.

After readiness, the runner recorded a fixed two-minute warm-up, then a separate ten-minute measurement without sending requests or polling Docker. It checked the HTTP response, container start times, and restart counts again before teardown. We scheduled Docker Desktop, Studio, OrbStack, then OrbStack, Studio, Docker Desktop. We ran one additional Studio trial and one additional Docker Desktop trial after finding that a background launch could leave a window visible. We stopped and restarted the runtime for each trial, then removed the test containers and volume at teardown. The other two runtimes were stopped. We audited window visibility and retained the trials with incomplete or different window conditions as separate observations. Image caches persisted across runs.

## What the counter covers

We sum changes in macOS’s per-process `ri_energy_nj` for the GUI, backend, VM, and their helpers, identifying processes by PID and birth time. The sampler reads counters every five seconds and includes processes present at both ends of an interval. Processes that start and exit between reads and inaccessible root services can escape accounting. Docker’s root networking helper was excluded. The sampler excludes its own client commands and detached cagent processes recorded before launching Docker Desktop. The raw per-executable breakdown shows each runtime’s coverage. [Counter reader](../tests/benchmarks/desktop/resource.c) · [Native sampler](../tests/benchmarks/energy/sample.m)

The initial trials used the existing Python desktop sampler at five-second intervals. The additional visibility-controlled trials used Bash and the native sampler. Both read the same macOS counters at the same interval. In side-by-side warm-ups, the native and reference samplers reported 3.879 and 3.874 mW for Studio, and 35.359 and 35.403 mW for Docker Desktop. A single sampler ran during each ten-minute measurement. The Bash report recomputes the values from the recorded CSVs.

These estimates cover energy macOS attributes to the measured processes. Attribution can vary by virtualization backend. The process totals leave out the display, some kernel work, other applications, and other system power. We did not measure wall power, battery discharge, or battery life. The fixed VM allocations and one idle workload also limit conclusions about factory settings, sustained requests, builds, and other computers.

## How this relates to OrbStack’s benchmarks

OrbStack measured ten-minute average power after its workloads settled. Its published tests included Kubernetes with Traefik and Grafana, self-hosted Supabase, and self-hosted Sentry. OrbStack reported its own 0.17.0 and Docker Desktop 4.22.0 on an M1 Max in 2023, generally at default settings. Our test adopts its ten-minute process-group power measure and uses a smaller database-backed API, newer app versions, matched VM budgets, and an M4 Max. The two studies answer different workload questions. [OrbStack’s workloads and methodology](https://docs.orbstack.dev/benchmarks)

Our earlier HTTP-server test sampled 30 seconds after a five-second warm-up. It used each installation's existing VM settings and a single container. Its percentages apply to that short test. [Docker Desktop HTTP-server results](docker-desktop.md) · [OrbStack HTTP-server results with Kubernetes off](orbstack.md)

## Reproduce

On the tested macOS version, the runner uses Bash, the system curl and jq, the Docker CLI, and a native counter reader compiled with Xcode Command Line Tools. The optional host logger records thermal state, power source, and cumulative system-wide CPU ticks once per minute. Run these commands from the repository root.

```sh
cd tests/benchmarks
clang -O2 -fobjc-arc -framework Foundation energy/sample.m desktop/resource.c -o energy/sample
clang -O2 -fobjc-arc -framework AppKit -framework CoreGraphics energy/window.m -o energy/window
clang -framework Foundation -framework IOKit energy/host.m -o /tmp/smol-bench-host
/tmp/smol-bench-host > host.csv &
host_logger=$!
```

Use a disposable benchmark workspace with no other running machines. Set Docker Desktop and OrbStack to 14 CPUs and 8 GiB, disable Kubernetes, and restart each runtime to apply its settings. For Studio, prepare the disposable container VM once, stop it, and set its boot configuration with the bundled engine. Launch Studio again before pulling the images.

```sh
studio="/Applications/Smol Studio.app/Contents"
"$studio/MacOS/smol-studio" --prepare-containers
engine="$studio/Resources/engine/smolvm"
"$engine" machine stop --name smol-studio-containers
"$engine" machine update --name smol-studio-containers --cpus 14 --mem 8192
```

Cache these two images on each Docker context before timing. The runner checks the image content independently of the registry or local tag.

```sh
ctx=smol  # repeat with desktop-linux and orbstack
pg=public.ecr.aws/docker/library/postgres@sha256:ddc1c45d23db7f0702f5a2727e28f24cbb75746f625c8c5083a190e50cf01740
api=docker.io/postgrest/postgrest@sha256:21d7a459a784fb2c239fd5ec67f4bcb10b1c5b83e9dcf6a79760b3eb44415ef6
docker --context "$ctx" pull --platform linux/arm64 "$pg"
docker --context "$ctx" pull --platform linux/arm64 "$api"
docker --context "$ctx" tag "$pg" smol-energy-postgres:arm64
docker --context "$ctx" tag "$api" smol-energy-postgrest:arm64
```

Before launching each desktop, record any detached Docker cagent processes already running.

```sh
export SMOL_BENCH_BASELINE="$PWD/cagent-baseline.txt"
ps -axwwo pid=,comm= | awk '/\/Docker\.app\/Contents\/Resources\/bin\/cagent$/' > "$SMOL_BENCH_BASELINE"
```

Stop the previous desktop and its VM, open and hide the app being tested, then run its corresponding command. Keep the Mac awake on AC power. Restart OrbStack between O1 and O2 as well. Run from the logged-in GUI session so the probe can verify the benchmark window stays off screen. For an SSH launch, set `ENERGY_WINDOW_LOG` to the output of `energy/window` collected in the GUI session at least once per minute.

```sh
bash energy/run.sh docker runs/D1
bash energy/run.sh studio runs/S1
bash energy/run.sh orbstack runs/O1
bash energy/run.sh orbstack runs/O2
bash energy/run.sh studio runs/S2
bash energy/run.sh docker runs/D2
kill "$host_logger"
bash energy/report.sh runs/{D1,S1,O1,O2,S2,D2}
```

To check the published numbers without running a VM, use the saved samples. From the repository root, this command should produce an empty diff.

```sh
r=tests/benchmarks/energy/results
bash tests/benchmarks/energy/report.sh "$r"/{D1,S1,O1,O2,S2,D2,S3,D3} | diff -u "$r/trials.csv" -
```
