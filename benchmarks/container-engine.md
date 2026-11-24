# Smol container engine benchmarks

On November 13, 2026, one M1 Mac mini (8 cores, 8 GiB, macOS 27.0.1) ran Docker Desktop 4.99.0 and the optimized Smol container engine in separate sessions. Both used Docker CLI 29.9.3, Compose 5.7.1, the same cached ARM64 images, and the same [Compose file](../tests/benchmarks/engine/compose.yaml) and [HTTP probe](../tests/benchmarks/engine/app.py). Engine-wide settings were left at their defaults. [Smol engine revision](https://github.com/smol-machines/smolvm/commit/764e59b11b92a32695c5501cc7683f1b8cc8fb15)

## Docker compatibility

Each fresh Compose trial started Postgres, Redis, and a Python service with a bind mount, a named volume, health checks, and a published port. The host waited for an HTTP response confirming that the app could connect to Postgres and ping Redis. Both engines passed all three trials. Median time to readiness was 2.59 s for Docker Desktop and 2.95 s for Smol.

Both engines also completed five Testcontainers PostgreSQL query trials and three Dev Containers setup, command, and cleanup trials. The Smol build failed a Buildx Dockerfile `COPY` test. A subsequent engine change addressed the permissions issue. These results describe the tested revision. Studio 1.0.0 subsequently passed the uncached and cached Buildx cases through its packaged Docker context. [Desktop workload checks](developer-workloads.md) [Recorded trials](../tests/benchmarks/engine/compatibility.csv) · [Buildx fix](https://github.com/smol-machines/smolvm/pull/2178)

## Speed

Medians from the same M1 run. The file tests used warm 1 KiB files. PostgreSQL ran five-second pgbench trials with four clients, two threads, scale factor 1, and fsync enabled. [Individual trials](../tests/benchmarks/engine/performance.csv)

| Workload | Runs per engine | Smol engine | Docker Desktop |
| --- | ---: | ---: | ---: |
| Cached container run and removal | 15 | 341.7 ms | 160.9 ms |
| Run `true` in a running container | 30 | 27.6 ms | 35.5 ms |
| HTTP request from host to app | 30 | 4.0 ms | 1.5 ms |
| PostgreSQL transactions per second | 5 | 3,128 | 2,546 |
| Read 5,000 bind-mounted files | 5 | 99.7 ms | 523.6 ms |
| Overwrite 1,000 bind-mounted files | 5 | 233.6 ms | 268.8 ms |
| Read 5,000 named-volume files | 5 | 100.9 ms | 33.5 ms |
| Overwrite 1,000 named-volume files | 5 | 242.5 ms | 17.0 ms |
| Host file creation to watcher command exit | 3 | 224.7 ms | 22.8 ms |

The write test opened, truncated, wrote, and closed each existing file without calling `fsync`. The watcher timer started before the host created a file and stopped when `docker exec` exited. The watcher accepted any matching event in the directory. [M4 Max follow-up with filename checks and separate notification timings](filesystem.md)

## CPU and memory

During the first trial, after the stack became ready, the harness sampled host processes once per second for 30 seconds with service health checks active. It tracked the Smol engine and its descendants, or Docker Desktop processes and their VM helpers. The Studio window was outside the measurement. The run used a fixed order on one host.

- **Memory** is the median of the summed macOS process physical footprints, in MiB. Shared pages and hypervisor accounting affect how closely the sum tracks incremental system RAM.
- **CPU** is total sampled process CPU time divided by elapsed wall time. To reproduce the percentage, sum `cpu_ns_delta` after the first row for each runtime, divide by the elapsed time between its first and last sample in nanoseconds, and multiply by 100. One fully occupied core is 100%. [Per-second measurements](../tests/benchmarks/engine/compose-samples.csv)

## Measuring the desktop apps

A Smol Studio versus Docker Desktop comparison needs both complete apps. Run one at a time on the same host with the same window state, cached images, Compose file, resource limits, and workload. Include the UI, helpers, and VMs for each app. Measure startup to a successful HTTP response, CPU and process memory with the stack running, and idle use after both apps’ idle timeouts. Repeat in alternating order.

For energy and battery life, use the same laptop unplugged at fixed brightness and power settings. Record energy consumed over equal idle and active intervals. Battery runtime requires a separate timed discharge test.
