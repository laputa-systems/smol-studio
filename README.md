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

Studio’s desktop interface uses GPU-accelerated rendering and requests a low-power graphics adapter.

**Built for coding agents.** Agents with shell access can start containers, read logs, and manage Linux VMs directly with the Docker and Smol CLIs.

![Smol Studio with the local dev machine running and its Console showing the Linux guest kernel](assets/machine-console.png)

## Smol Studio vs. Docker Desktop

We ran the same Python HTTP server on an M4 Max MacBook Pro, one app at a time. Both windows were hidden. The table shows the median of three runs on AC power.

| | Smol Studio 0.1.0 | Docker Desktop 4.56.0 |
| --- | ---: | ---: |
| Memory with the server idle | 210 MiB | 1,899 MiB |
| CPU with the server idle | 0.45% | 9.40% |
| Start container and serve first request | 0.64 s | 0.62 s |
| Hash 8 GiB | 4.59 s | 4.65 s |
| CPU energy to hash 8 GiB | 4.58 J | 4.72 J |

Memory includes each app’s UI, helpers, and VM. CPU is a percentage of one core. Energy is macOS’s estimate for CPU work. We didn’t measure battery life. [Reproduce the benchmark](benchmarks/2026-11-23/README.md#reproduce-the-comparison) · [Results and samples](benchmarks/2026-11-23/README.md#results)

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
