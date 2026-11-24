<p align="center">
  <img src="assets/brand-mark.png" alt="Smol Studio" width="80">
</p>

<p align="center">
  <a href="https://github.com/smol-machines/smol-studio/actions/workflows/studio.yml"><img src="https://github.com/smol-machines/smol-studio/actions/workflows/studio.yml/badge.svg?branch=main" alt="Desktop CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-Apache_2.0-blue.svg" alt="Apache 2.0 license"></a>
  <a href="https://discord.gg/E5r8rEWY9J"><img src="https://img.shields.io/badge/Discord-Join-5865F2?logo=discord&amp;logoColor=white" alt="Join the Smol community on Discord"></a>
</p>

# Smol Studio

**A Docker Desktop replacement for local containers and Compose on macOS and Linux.** Containers share one smolvm microVM to keep resource use low.

On Apple Silicon, dedicated Linux VMs can run x86-64 images with Rosetta. Coding agents can manage containers and VMs through the Docker and Smol CLIs.

![Smol Studio with the local dev machine running and its Console showing the Linux guest kernel](assets/machine-console.png)

## Smol Studio vs. Docker Desktop and OrbStack

With a database API idle on an M4 Max MacBook Pro, Studio averaged 95% less estimated CPU power than Docker Desktop and 55% less than OrbStack. OrbStack served the first request fastest. Studio took the longest to overwrite host-mounted files.

| Workload | Smol Studio 1.0.0 | Docker Desktop 4.56.0 | OrbStack 2.2.5 |
| --- | ---: | ---: | ---: |
| Estimated CPU power, idle database API (two 10-minute runs) | 1.8 mW | 34.3 mW | 4.1 mW |
| Memory with an idle HTTP server | 752 MiB | 1,946 MiB | 1,016 MiB |
| Compose start to first HTTP response | 0.72 s | 0.79 s | 0.51 s |
| Overwrite 1,000 host-mounted files | 319.5 ms | 242.4 ms | 84.8 ms |

Kubernetes was off throughout. The power test used identical VM sizes. The other tests used each app’s configured VM size. [Full results and reproduction steps](benchmarks/README.md)

## Bring your work from Docker Desktop or OrbStack

If you need the data in an existing container, choose **Home → Import from Docker Desktop or OrbStack…** and select the source. Select the containers and review the plan. Confirming the import stops the selected originals, copies their writable files and local volumes, and verifies the volume contents and ownership.

Start the copies from **Containers** when you’re ready. The original containers and volumes stay on the source engine. Host-mounted folders stay on your computer. [Tested workflows and a Compose migration walkthrough](benchmarks/developer-workloads.md)

## Development

Studio’s GPU-accelerated desktop is written in Rust with egui and wgpu. CI builds and tests the desktop app on Linux, macOS, and Windows. From the repository root, run the same formatting, lint, and Rust test commands used in [desktop CI](.github/workflows/studio.yml).

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

[Smol documentation](https://www.smolmachines.com/docs/) · [smol CLI and SDKs](https://github.com/smol-machines/smol) · [smolvm runtime](https://github.com/smol-machines/smolvm)
