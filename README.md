<p align="center">
  <img src="assets/brand-mark.png" alt="Smol Studio" width="80">
</p>

<p align="center">
  <a href="https://github.com/smol-machines/smol-studio/actions/workflows/studio.yml"><img src="https://github.com/smol-machines/smol-studio/actions/workflows/studio.yml/badge.svg?branch=main" alt="Desktop CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-Apache_2.0-blue.svg" alt="Apache 2.0 license"></a>
  <a href="https://discord.gg/E5r8rEWY9J"><img src="https://img.shields.io/badge/Discord-Join-5865F2?logo=discord&amp;logoColor=white" alt="Join the Smol community on Discord"></a>
</p>

# Smol Studio

A Docker Desktop replacement for containers, Compose, Kubernetes, and Linux VMs on macOS and Linux. In our M4 Max idle web server test, Studio had **61% lower memory usage** and **82% lower CPU utilization** than Docker Desktop.

![Linux VM console in Smol Studio](assets/machine-console.png)

## Try Studio

Local containers, Compose, Kubernetes, and Linux VMs work without a Smol account. Sign in to use Smol Cloud.

Choose **Home → Open project…**, select your Compose folder, and click **Run project**. Check the services with `docker --context smol compose ps`.

To run from source, use Rust 1.95+ and `cargo run --locked --bin smol-studio`. Containers require the Smol CLI, a compatible smolvm engine, and Docker CLI with Compose. The macOS package bundles them. Local VMs on Linux require access to `/dev/kvm`. [macOS build instructions](packaging/README.md)

## Smol Studio vs. Docker Desktop and OrbStack

Tested on a 36 GB M4 Max MacBook Pro. [M1 Mac mini results](benchmarks/m1-mini/README.md) · [Raw samples and reproduction scripts](benchmarks/README.md)

### Idle memory, CPU, and energy

| Workload | Smol Studio 1.0.0 | Docker Desktop 4.56.0 | Studio vs. Docker Desktop | OrbStack 2.2.5 | Studio vs. OrbStack |
| --- | ---: | ---: | ---: | ---: | ---: |
| Memory usage with an idle HTTP server | 752 MiB | 1,946 MiB | 61% lower memory usage | 1,016 MiB | 26% lower memory usage |
| CPU utilization with an idle HTTP server (% of one core) | 0.96% | 5.22% | 82% lower CPU utilization | 1.79% | 46% lower CPU utilization |
| Average CPU power from macOS counters, idle database API (two 10-minute runs) | 1.8 mW | 34.3 mW | 95% lower CPU power | 4.1 mW | 56% lower CPU power |

VM memory limits for the HTTP test were 4 GiB (Studio), 8 GiB (Docker Desktop), and 16 GiB (OrbStack). The power test used 8 GiB each. [Energy measurements](benchmarks/resources/energy/README.md#results) · [Empty-desktop results](benchmarks/resources/http/README.md#results)

### Application performance

Cold starts use an existing workspace. Compose starts use a cached image. The hash row times the full Compose command, including Python startup.

| Workload | Smol Studio 1.0.0 | Docker Desktop 4.56.0 | Studio vs. Docker Desktop | OrbStack 2.2.5 | Studio vs. OrbStack |
| --- | ---: | ---: | ---: | ---: | ---: |
| **Cold start** (desktop and engine stopped → `docker info` succeeds) | 1.54 s | 3.09 s | 101% faster | 1.79 s | 16% faster |
| Compose startup to first HTTP response (engine running) | 0.72 s | 0.79 s | 10% faster | 0.51 s | 29% slower |
| Clean NGINX image build | 7.66 s | 8.22 s | 7% faster | 8.42 s | 10% faster |
| Edit one C file, rebuild, and serve the updated page (Studio with smolvm 1.36.1) | 5.01 s | 4.33 s | 14% slower | 4.46 s | 11% slower |
| [Hash 8 GiB (one-CPU limit)](benchmarks/resources/http/hash/refill/README.md) | 4.64 s | 4.68 s | 1% faster | 5.27 s | 14% faster |

With the external smolvm 1.37.3 release, Studio served the first HTTP response after NGINX reused a released port in **17.5 ms**, versus **24 ms** for Docker Desktop (median of six runs each). Listening for Docker events cut Studio’s port discovery time from **881 ms to 19.5 ms** in a separate controlled test. [Timings and reproduction steps](benchmarks/application-performance/replacement/README.md#released-smolvm-1373-on-the-m4-max)

### Filesystem performance

| Workload | Smol Studio 1.0.0 | Docker Desktop 4.56.0 | Studio vs. Docker Desktop | OrbStack 2.2.5 | Studio vs. OrbStack |
| --- | ---: | ---: | ---: | ---: | ---: |
| Create 1,000 files in a named volume | 18.5 ms | 21.3 ms | 15% faster | 18.8 ms | 2% faster |
| Overwrite 1,000 files in a named volume | 27.3 ms | 27.1 ms | 1% slower | 17.6 ms | 36% slower |
| Overwrite and sync each of 100 files in a named volume | 56.7 ms | 74.3 ms | 31% faster | 92.7 ms | 63% faster |
| Overwrite 1,000 host-mounted files | 319.5 ms | 242.4 ms | 24% slower | 84.8 ms | 73% slower |
| Host edit to file watcher acknowledgment | 12.0 ms | 12.3 ms | 3% faster | 100.4 ms | 737% faster |

### App size on macOS

| App | Installed bundle size | Space saved with Studio |
| --- | ---: | ---: |
| Smol Studio 1.0.0 | 347 MiB | — |
| Docker Desktop 4.56.0 | 2,219 MiB | 84% |
| OrbStack 2.2.5 | 702 MiB | 51% |

Bundle sizes exclude VM disks, images, and volumes. [Size measurements](benchmarks/app-size/README.md)

## Migration

Choose **Home → Import from Docker Desktop or OrbStack…**. Confirming stops the selected containers and copies their writable files and volumes. [Compose migration walkthrough](benchmarks/compatibility/README.md#move-a-compose-project-with-database-records)

## Development

Studio uses Rust, egui, and wgpu for GPU-accelerated rendering. [Build and test commands](.github/workflows/studio.yml) · [Tested workflows](benchmarks/compatibility/README.md) · [Smol documentation](https://www.smolmachines.com/docs/)
