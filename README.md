<p align="center">
  <img src="assets/brand-mark.png" alt="Smol Studio" width="80">
</p>

<p align="center">
  <a href="https://github.com/smol-machines/smol-studio/actions/workflows/studio.yml"><img src="https://github.com/smol-machines/smol-studio/actions/workflows/studio.yml/badge.svg?branch=main" alt="Desktop CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-Apache_2.0-blue.svg" alt="Apache 2.0 license"></a>
  <a href="https://discord.gg/E5r8rEWY9J"><img src="https://img.shields.io/badge/Discord-Join-5865F2?logo=discord&amp;logoColor=white" alt="Join the Smol community on Discord"></a>
</p>

# Smol Studio

**A Docker Desktop replacement for local containers and Compose on macOS and Linux.** Studio is built on smolvm, our microVM runtime optimized for low resource use. Containers share one Linux kernel, and Studio watches for file changes only in host paths mounted by running containers. New container workspaces use the `smol` Docker context for CLI and Compose. Named volumes live on the VM’s Linux disk. For a separate kernel, create a machine under **Machines → New machine**. On Apple Silicon with Rosetta installed, a local machine can run a `linux/amd64` container image. Enable **Run Intel Linux binaries (Rosetta)** when creating it.

Existing `smol` contexts keep their engine and data. The shared VM mounts your home directory at its host path for project bind mounts and forwards listening TCP ports above 1023 to host loopback. Use a published port to open a web app. To prepare the same container workspace from a terminal, run `smol-studio --prepare-containers`.

Studio’s desktop interface uses GPU-accelerated rendering and requests a low-power graphics adapter.

**Built for coding agents.** Agents with shell access can start containers, read logs, and manage Linux VMs directly with the Docker and Smol CLIs.

![Smol Studio with the local dev machine running and its Console showing the Linux guest kernel](assets/machine-console.png)

## Smol Studio vs. Docker Desktop and OrbStack

We ran the same containers on a 14-core M4 Max MacBook Pro. Kubernetes was off in all three apps. With a database API idle for ten minutes, Studio averaged 95% less estimated CPU power than Docker Desktop and 55% less than OrbStack across two runs per app.

| Workload | Smol Studio 1.0.0 | Docker Desktop 4.56.0 | OrbStack 2.2.5 |
| --- | ---: | ---: | ---: |
| Mean estimated CPU power, idle database API (10 min, runs 1 / 2) | 1.65 / 2.00 mW | 35.33 / 33.32 mW | 4.22 / 3.92 mW |
| Memory with HTTP server idle | 752 MiB | 1,946 MiB | 1,016 MiB |
| CPU with HTTP server idle (% of one core) | 0.96% | 5.22% | 1.79% |
| Estimated CPU energy with HTTP server idle for 30 seconds | 0.047 J | 0.975 J | 0.160 J |
| Start container and serve first request | 0.72 s | 0.79 s | 0.51 s |
| Hash 8 GiB | 5.04 s | 4.85 s | 4.66 s |
| Estimated CPU energy to hash 8 GiB | 4.64 J | 4.72 J | 4.66 J |
| Create 1,000 named-volume files | 18.5 ms | 21.3 ms | 18.8 ms |
| Overwrite 1,000 named-volume files | 27.3 ms | 27.1 ms | 17.6 ms |
| Overwrite 1,000 host-mounted files | 319.5 ms | 242.4 ms | 84.8 ms |
| Edit a host file → watcher acknowledgment | 12.0 ms | 12.3 ms | 100.4 ms |
| Create a host file → watcher command exits | 59.2 ms | 25.1 ms | 22.2 ms |

The database API row shows both window-verified runs with matched VM sizes. The HTTP and filesystem tests used each installation’s VM settings. Memory and CPU energy include the desktop app, its helpers, and its VM. We didn’t measure battery life. [Ten-minute energy test](benchmarks/energy.md) · [Docker Desktop results](benchmarks/docker-desktop.md) · [OrbStack results](benchmarks/orbstack.md) · [Named volumes](benchmarks/named-volumes.md) · [File watching](benchmarks/filesystem.md)

## Bring your work from Docker Desktop or OrbStack

If you need the data in an existing container, choose **Home → Import from Docker Desktop or OrbStack…** and select the source. Select the containers and review the plan. Confirming the import stops the selected originals, copies their writable files and local volumes, and verifies the volume contents and ownership.

Start the copies from **Containers** when you’re ready. The original containers and volumes stay on the source engine. Host-mounted folders stay on your computer. [Tested workflows and a Compose migration walkthrough](benchmarks/developer-workloads.md)

## Development

Studio is written in Rust with egui and wgpu. CI builds and tests the desktop app on Linux, macOS, and Windows. From the repository root, run the same formatting, lint, and Rust test commands used in [desktop CI](.github/workflows/studio.yml).

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

[Smol documentation](https://www.smolmachines.com/docs/) · [smol CLI and SDKs](https://github.com/smol-machines/smol) · [smolvm runtime](https://github.com/smol-machines/smolvm)
