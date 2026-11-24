<p align="center">
  <img src="assets/brand-mark.png" alt="Smol Studio" width="80">
</p>

<p align="center">
  <a href="https://github.com/smol-machines/smol-studio/actions/workflows/studio.yml"><img src="https://github.com/smol-machines/smol-studio/actions/workflows/studio.yml/badge.svg?branch=main" alt="Desktop CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-Apache_2.0-blue.svg" alt="Apache 2.0 license"></a>
  <a href="https://discord.gg/E5r8rEWY9J"><img src="https://img.shields.io/badge/Discord-Join-5865F2?logo=discord&amp;logoColor=white" alt="Join the Smol community on Discord"></a>
</p>

# Smol Studio

**Smol Studio, a Docker Desktop replacement for containers and Linux VMs, had 61% lower memory usage and 82% lower CPU utilization than Docker Desktop in our M4 Max idle web server test.**

Studio runs Docker and Compose in a shared smolvm Linux VM on macOS and Linux. You can also create a local Kubernetes cluster or a separate VM. On Apple Silicon, a dedicated VM can run x86-64 images with Rosetta. Shells and coding agents use the Docker and Smol CLIs directly. [Tested Buildx, Testcontainers, Dev Containers, and Rosetta workflows](benchmarks/developer-workloads.md)

![Smol Studio with the local dev machine running and its Console showing the Linux guest kernel](assets/machine-console.png)

## Try Studio

From a checkout with Rust 1.95 or newer, launch the desktop with `cargo run --locked --bin smol-studio`. Container workflows also need the Smol CLI, a Studio-compatible smolvm engine, and Docker CLI with Compose. The macOS package bundles these tools. On Linux, local VMs require access to `/dev/kvm`. [macOS build instructions](packaging/README.md)

Choose **Home → Open project…**, select a folder with a Compose file, and click **Run project**. From that folder, check the services with `docker --context smol compose ps`.

## Smol Studio vs. Docker Desktop and OrbStack

The tables below are from a 14-core M4 Max MacBook Pro with 36 GB of memory. In a fresh-launch check on an 8 GB M1 Mac mini, the idle HTTP server used 574 MiB with Studio, 1,261 MiB with Docker Desktop 4.99.0, and 696 MiB with OrbStack. [M1 measurements](benchmarks/m1-mini.md)

### Idle memory, CPU, and energy

We measured memory usage and CPU utilization with an idle HTTP server. For energy, we ran an idle database API and averaged the CPU power that macOS attributed to each app and its VM over two ten-minute runs. [Energy samples and host settings](benchmarks/energy.md#results)

| Workload | Smol Studio 1.0.0 | Docker Desktop 4.56.0 | Studio vs. Docker Desktop | OrbStack 2.2.5 | Studio vs. OrbStack |
| --- | ---: | ---: | ---: | ---: | ---: |
| Memory usage with an idle HTTP server | 752 MiB | 1,946 MiB | 61% lower memory usage | 1,016 MiB | 26% lower memory usage |
| CPU utilization with an idle HTTP server (% of one core) | 0.96% | 5.22% | 82% lower CPU utilization | 1.79% | 46% lower CPU utilization |
| Average CPU power from macOS counters, idle database API (two 10-minute runs) | 1.8 mW | 34.3 mW | 95% lower CPU power | 4.1 mW | 56% lower CPU power |

The HTTP tests used a 4 GiB VM for Studio, an 8 GiB VM for Docker Desktop, and a 16 GiB VM for OrbStack. The power test used 8 GiB for each.

With no containers running, Studio used 597 MiB of memory and 0.87% of one core. Docker Desktop used 1,917 MiB and 6.07%. Each app was sampled once for 30 seconds after six idle minutes. [Empty-desktop results](benchmarks/docker-desktop.md#results)

### Application performance

Studio had the fastest median desktop cold start and clean NGINX build. OrbStack served the Compose app first. Docker Desktop served the updated page first after a one-file edit.

For a desktop cold start, the app and engine begin stopped with the workspace already set up. The Compose test starts a new container on a running engine using a cached image.

Speed comparisons use the times shown. **Parity** means the measured speeds differ by at most 5%.

| Workload | Smol Studio 1.0.0 | Docker Desktop 4.56.0 | Studio vs. Docker Desktop | OrbStack 2.2.5 | Studio vs. OrbStack |
| --- | ---: | ---: | ---: | ---: | ---: |
| **Cold start** (desktop and engine stopped → `docker info` succeeds) | 1.54 s | 3.09 s | 101% faster | 1.79 s | 16% faster |
| Compose startup to first HTTP response (engine running) | 0.72 s | 0.79 s | 10% faster | 0.51 s | 29% slower |
| Clean NGINX image build | 7.66 s | 8.22 s | 7% faster | 8.42 s | 10% faster |
| Edit one C file, rebuild, and serve the updated page | 5.01 s | 4.33 s | 14% slower | 4.46 s | 11% slower |
| Hash 8 GiB | 5.04 s | 4.85 s | Parity | 4.66 s | 8% slower |

### Filesystem performance

Studio was fastest when each write to a named volume had to sync to disk. OrbStack was fastest at overwriting host-mounted files. Studio and Docker Desktop both detected a host edit in about 12 ms.

| Workload | Smol Studio 1.0.0 | Docker Desktop 4.56.0 | Studio vs. Docker Desktop | OrbStack 2.2.5 | Studio vs. OrbStack |
| --- | ---: | ---: | ---: | ---: | ---: |
| Create 1,000 files in a named volume | 18.5 ms | 21.3 ms | 15% faster | 18.8 ms | Parity |
| Overwrite 1,000 files in a named volume | 27.3 ms | 27.1 ms | Parity | 17.6 ms | 36% slower |
| Overwrite and sync each of 100 files in a named volume | 56.7 ms | 74.3 ms | 31% faster | 92.7 ms | 63% faster |
| Overwrite 1,000 host-mounted files | 319.5 ms | 242.4 ms | 24% slower | 84.8 ms | 73% slower |
| Host edit to file watcher acknowledgment | 12.0 ms | 12.3 ms | Parity | 100.4 ms | 737% faster |

These tables cover the installed versions shown. The power, desktop launch, and NGINX tests used 14 vCPUs and 8 GiB per VM with Kubernetes off. [Startup and build samples](benchmarks/build-and-startup.md) · [Benchmark results and Bash reproduction commands](benchmarks/README.md)

### App size on macOS

| App | Installed bundle size | Space saved with Studio |
| --- | ---: | ---: |
| Smol Studio 1.0.0 | 347 MiB | — |
| Docker Desktop 4.56.0 | 2,219 MiB | 84% |
| OrbStack 2.2.5 | 702 MiB | 51% |

Measured on the M4 Max. VM disks, images, and volumes are stored separately. [Size measurements and command](benchmarks/app-size.md)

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
