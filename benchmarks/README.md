# Benchmarks

Recompute the Studio and Docker Desktop HTTP-server and hash results from the repository root with Bash and jq.

```sh
bash tests/benchmarks/desktop/report.sh tests/benchmarks/desktop/trials.csv
```

[Developer workload checks](developer-workloads.md) cover Buildx, Testcontainers, Dev Containers, migration, Intel Linux binaries, Mac commands, and local Kubernetes images.

- [M1 Mac mini reproduction](m1-mini.md) covers startup, builds, and idle HTTP-server measurements on an 8 GB Mac mini with Docker Desktop 4.99.0.
- [macOS app size](app-size.md) compares disk space occupied by the three Apple Silicon app bundles.
- [Desktop startup and NGINX builds](build-and-startup.md) compares desktop cold start to Docker readiness, a clean image build, and a one-file rebuild through the first updated HTTP response across all three apps.
- [Ten-minute CPU-energy comparison](energy.md) measures Studio, Docker Desktop, and OrbStack with identical VM budgets and a database-backed API.
- [Smol Studio vs. Docker Desktop](docker-desktop.md) compares Studio 1.0.0 and Docker Desktop 4.56.0 on an M4 Max. Includes memory, CPU, startup time, CPU energy, raw samples, and reproduction steps.
- [Smol Studio vs. OrbStack](orbstack.md) compares Compose and filesystem workloads on the M4 Max with Kubernetes off in both apps. Includes OrbStack’s earlier Kubernetes-on results.
- [Smol container engine](container-engine.md) covers Docker compatibility, PostgreSQL throughput, and filesystem performance on an M1 Mac mini.
- [Named volumes and file watching](filesystem.md) compares both desktop apps on the M4 Max, including writes inside the container and host edits to an existing file.
- [Docker named volumes](named-volumes.md) compares file creation, overwrites, and explicit syncs on the two apps’ Linux-backed volumes. Includes cross-container sharing and persistence checks.
