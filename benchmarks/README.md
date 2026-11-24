# Benchmarks

[Studio vs. Docker Desktop and OrbStack](../README.md#smol-studio-vs-docker-desktop-and-orbstack) · [M1 Mac mini results](m1-mini.md#results)

| Category | Workload | M4 Max results and method | M1 Mac mini results |
| --- | --- | --- | --- |
| **Idle memory, CPU, and energy** | Memory usage and CPU utilization with an idle HTTP server | [Studio and Docker Desktop](docker-desktop.md#results) · [OrbStack](orbstack.md) | [HTTP trials](m1-mini.md#results) |
| | CPU energy over ten minutes with an idle database API | [Three-way comparison](energy.md#results) | — |
| **Application performance** | Desktop cold start, clean NGINX build, one-file rebuild | [Startup and builds](build-and-startup.md#results) | [Startup and builds](m1-mini.md#results) |
| | Compose startup to first HTTP response, SHA-256 hash of 8 GiB | [Studio and Docker Desktop](docker-desktop.md#results) · [OrbStack](orbstack.md) | [Compose and hashing](m1-mini.md#results) |
| **Filesystem performance** | Named-volume writes and syncs, host-mounted writes, file-change notifications | [Named volumes](named-volumes.md) · [Host mounts and watchers](filesystem.md) · [OrbStack](orbstack.md) | — |
| **App size on macOS** | Installed app bundle | [Bundle sizes](app-size.md) | [Bundle sizes](../tests/benchmarks/bundle-size/m1-mini.tsv) |

## Reproduce

Each report includes the workload, versions, and reproduction steps. The ten-minute power and desktop filesystem comparisons ran on the M4 Max only. [Raw data and scripts](../tests/benchmarks/) · [M1 reproduction steps](m1-mini.md#reproduce)

To recompute the published M4 Max HTTP and hash medians for all three desktops, run this from the repository root with Bash and jq.

```sh
bash tests/benchmarks/desktop/report.sh tests/benchmarks/desktop/trials.csv \
  tests/benchmarks/orbstack/kubernetes-off/trials.csv
```

## Other reports

- [Developer workflow checks](developer-workloads.md) cover Buildx, Testcontainers, Dev Containers, migration, Rosetta, and Kubernetes.
- [Earlier M1 engine benchmarks](container-engine.md) cover PostgreSQL throughput, container operations, and file I/O with the Studio desktop closed.
