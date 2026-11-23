<p align="center">
  <img src="assets/brand-mark.png" alt="Smol Studio" width="80">
</p>

<p align="center">
  <a href="https://github.com/smol-machines/smol-studio/actions/workflows/studio.yml"><img src="https://github.com/smol-machines/smol-studio/actions/workflows/studio.yml/badge.svg?branch=main" alt="Desktop CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-Apache_2.0-blue.svg" alt="Apache 2.0 license"></a>
  <a href="https://discord.gg/E5r8rEWY9J"><img src="https://img.shields.io/badge/Discord-Join-5865F2?logo=discord&amp;logoColor=white" alt="Join the Smol community on Discord"></a>
</p>

# Smol Studio

**A drop-in Docker Desktop replacement for local Docker CLI and Compose workflows on macOS and Linux.** Select the `smol` Docker context to run the same commands and Compose files. You can also run Linux VMs directly in Studio.

**Built for coding agents.** Agents with shell access can start containers, read logs, and manage Linux VMs directly with the Docker and Smol CLIs.

![Smol Studio with the local dev machine running and its Console showing the Linux guest kernel](assets/machine-console.png)

## Smol vs. Docker Desktop

We ran Postgres, Redis, and a Python app on an M1 Mac mini using the same Compose file for both engines. In the first 30 seconds after the services were ready, the Smol engine used **54% less memory and 61% less CPU** than Docker Desktop.

| Three-service stack | Smol engine | Docker Desktop |
| --- | ---: | ---: |
| Median process memory | 715 MiB | 1,544 MiB |
| Mean CPU (% of one core) | 8.36% | 21.57% |
| Median startup time (3 runs) | 2.95 s | 2.59 s |

The memory and CPU figures exclude the Studio window. We haven’t measured power use or battery life.

Both engines passed the Testcontainers and Dev Containers tests. Smol failed one Buildx test at the Dockerfile’s `COPY` step. [Benchmark details and data](benchmarks/2026-11-13/README.md)

## Bring your work from Docker Desktop

If you need the data in an existing container, choose **Home → Import from Docker Desktop…**. Select the containers and review the plan. Confirming the import stops the selected originals, copies their writable files and local volumes, and verifies the volume contents and ownership.

Start the copies from **Containers** when you’re ready. The original containers and volumes stay in Docker Desktop. Host-mounted folders stay on your computer.

## Development

Studio is written in Rust with egui and wgpu. CI builds and tests the desktop app on Linux, macOS, and Windows. From the repository root, run the same formatting, lint, and Rust test commands used in [desktop CI](.github/workflows/studio.yml).

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

[Smol documentation](https://www.smolmachines.com/docs/) · [smol CLI and SDKs](https://github.com/smol-machines/smol) · [smolvm runtime](https://github.com/smol-machines/smolvm)
