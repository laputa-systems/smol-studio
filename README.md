<p align="center">
  <img src="assets/brand-mark.png" alt="Smol Studio" width="80">
</p>

<p align="center">
  <a href="https://github.com/smol-machines/smol-studio/actions/workflows/studio.yml"><img src="https://github.com/smol-machines/smol-studio/actions/workflows/studio.yml/badge.svg?branch=main" alt="Desktop CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-Apache_2.0-blue.svg" alt="Apache 2.0 license"></a>
  <a href="https://discord.gg/E5r8rEWY9J"><img src="https://img.shields.io/badge/Discord-Join-5865F2?logo=discord&amp;logoColor=white" alt="Join the Smol community on Discord"></a>
</p>

# Smol Studio

**Smol Studio is a minimalist Docker Desktop replacement that used 61% less memory and 95% less CPU energy in our M4 Max idle tests.**

Studio runs containers and Compose in a shared smolvm microVM on macOS and Linux. Create a local cluster in **Kubernetes → New cluster**. On Apple Silicon, dedicated Linux VMs can run x86-64 images with Rosetta. Coding agents can manage containers and VMs through the Docker and Smol CLIs.

![Smol Studio with the local dev machine running and its Console showing the Linux guest kernel](assets/machine-console.png)

## Smol Studio vs. Docker Desktop and OrbStack

### Idle energy and resource use

On the M4 Max, Studio used the least memory and CPU with an idle web server and drew the least CPU power with an idle database API.

| Workload | Smol Studio 1.0.0 | Docker Desktop 4.56.0 | Studio vs. Docker Desktop | OrbStack 2.2.5 | Studio vs. OrbStack |
| --- | ---: | ---: | ---: | ---: | ---: |
| Average CPU power from macOS counters, idle database API (two 10-minute runs) | 1.8 mW | 34.3 mW | 95% less CPU power | 4.1 mW | 56% less CPU power |
| Memory with an idle HTTP server | 752 MiB | 1,946 MiB | 61% less memory | 1,016 MiB | 26% less memory |
| CPU with an idle HTTP server (% of one core) | 0.96% | 5.22% | 82% less CPU | 1.79% | 46% less CPU |

With no containers running, Studio used 597 MiB of memory and 0.87% of one core. Docker Desktop used 1,917 MiB and 6.07%. Each app was sampled once for 30 seconds after six idle minutes. [Empty-desktop results](benchmarks/docker-desktop.md#results)

### Application performance

Studio was fastest to get Docker ready and build NGINX from scratch. After a one-file edit, Docker Desktop served the updated page first.

In the performance tables, **Parity** means Studio’s measured speed was within 5% of the other desktop’s.

| Workload | Smol Studio 1.0.0 | Docker Desktop 4.56.0 | Studio vs. Docker Desktop | OrbStack 2.2.5 | Studio vs. OrbStack |
| --- | ---: | ---: | ---: | ---: | ---: |
| Desktop launch to first successful `docker info` | 1.54 s | 3.09 s | 101% faster | 1.79 s | 16% faster |
| Compose start to first HTTP response | 0.72 s | 0.79 s | 10% faster | 0.51 s | 29% slower |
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

The power, desktop launch, and NGINX tests used 14 vCPUs and 8 GiB per VM with Kubernetes off. The remaining tests used each app’s configured VM size. [Startup and build samples](benchmarks/build-and-startup.md) · [Benchmark results and Bash reproduction commands](benchmarks/README.md)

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
