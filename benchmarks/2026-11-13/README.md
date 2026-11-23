# Docker workflow benchmark · November 13, 2026

One M1 Mac mini (8 cores, 8 GiB, macOS 27.0.1) ran Docker Desktop 4.99.0 and the optimized Smol container engine in separate sessions. Both used Docker CLI 29.9.3, Compose 5.7.1, the same cached ARM64 images, and the same [Compose file](compose.yaml) and [HTTP probe](app.py). Engine-wide settings were left at their defaults. [Smol engine revision](https://github.com/smol-machines/smolvm/commit/764e59b11b92a32695c5501cc7683f1b8cc8fb15)

## Docker compatibility

Each fresh Compose trial started Postgres, Redis, and a Python service with a bind mount, a named volume, health checks, and a published port. The host waited for an HTTP response confirming that the app could connect to Postgres and ping Redis. Both engines passed all three trials. Median time to readiness was 2.59 s for Docker Desktop and 2.95 s for Smol.

Both engines also completed five Testcontainers PostgreSQL query trials and three Dev Containers setup, command, and cleanup trials. The Smol build failed a Buildx Dockerfile `COPY` test. A subsequent engine change addressed the permissions issue. These results describe the tested revision. [Recorded trials](compatibility.csv) · [Buildx fix](https://github.com/smol-machines/smolvm/pull/2178)

## CPU and memory

During the first trial, after the stack became ready, the harness sampled host processes once per second for 30 seconds with service health checks active. It tracked the Smol engine and its descendants, or Docker Desktop processes and their VM helpers. The Studio window was outside the measurement. The run used a fixed order on one host.

- **Memory** is the median of the summed macOS process physical footprints, in MiB. Shared pages and hypervisor accounting affect how closely the sum tracks incremental system RAM.
- **CPU** is total sampled process CPU time divided by elapsed wall time. To reproduce the percentage, sum `cpu_ns_delta` after the first row for each runtime, divide by the elapsed time between its first and last sample in nanoseconds, and multiply by 100. One fully occupied core is 100%. [Per-second measurements](compose-samples.csv)

## Energy and battery life

The run collected CPU time and memory footprint. Establishing an energy advantage requires a separate laptop comparison. Run the same workload with each complete desktop app, alternate the order across trials, and hold display brightness, power mode, and duration constant. Report whole-system watt-hours for both idle and active workloads. A battery-runtime claim also requires unplugged runtime measurements.
