<p align="center">
  <img src="assets/brand-mark.png" alt="Smol Studio" width="80">
</p>

<p align="center">
  <a href="https://github.com/smol-machines/smol-studio/actions/workflows/studio.yml"><img src="https://github.com/smol-machines/smol-studio/actions/workflows/studio.yml/badge.svg?branch=main" alt="Desktop CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-Apache_2.0-blue.svg" alt="Apache 2.0 license"></a>
  <a href="https://discord.gg/E5r8rEWY9J"><img src="https://img.shields.io/badge/Discord-Join-5865F2?logo=discord&amp;logoColor=white" alt="Join the Smol community on Discord"></a>
</p>

# Smol Studio

**A Docker Desktop replacement for running containers and Linux VMs, designed to keep CPU and memory use low and extend laptop battery life.** On macOS and Linux, bring your containers and their data over from Docker Desktop and keep using the Docker CLI.

**Built for coding agents.** Agents with shell access can start containers, read logs, and manage Linux VMs directly with the Docker and Smol CLIs. [Use Studio with a coding agent](#use-studio-with-a-coding-agent)

![Smol Studio with the local dev machine running and its Console showing the Linux guest kernel](assets/machine-console.png)

## Bring your work from Docker Desktop

If you need the data in an existing container, choose **Home → Import from Docker Desktop…**. Select the containers and review the plan. Confirming the import stops the selected originals, copies their writable files and local volumes, and verifies the volume contents and ownership.

Start the copies from **Containers** when you’re ready. The original containers and volumes stay in Docker Desktop. Host-mounted folders stay on your computer.

## Resource usage

**Activity Monitor** shows CPU, memory, and disk I/O by process. On Apple Silicon laptops, **Battery equiv.** expresses CPU energy consumed since monitoring resumed as a percentage of full battery capacity.

To compare runtimes, run the same workload separately in Studio and Docker Desktop. Measure host CPU and memory after startup settles. For battery drain, compare charge lost over equal unplugged intervals at the same brightness.

## Run from source

Install Rust 1.95+ and put the [Smol CLI](https://github.com/smol-machines/smol#cli) on your `PATH`. For containers, also install a Studio-compatible `smolvm` engine, Docker CLI, and Compose plugin.

For local VMs on Linux, enable access to `/dev/kvm`. On Linux x86_64, use the [v1.35.0 CLI bundle](https://github.com/smol-machines/smol/releases/download/v1.35.0/smol-1.35.0-linux-x86_64.tar.gz). The standalone v1.36.1 bundle failed to boot the test VM.

On Debian or Ubuntu, install the build dependencies first.

```sh
sudo apt-get install build-essential pkg-config cmake perl libxkbcommon-dev \
  libwayland-dev libx11-dev libvulkan-dev libfontconfig1-dev libsecret-1-0
```

```sh
git clone https://github.com/smol-machines/smol-studio.git
cd smol-studio
cargo run --locked --bin smol-studio
```

To select another CLI, append `-- --cli /path/to/smol` to the Cargo command.

## Run your Compose project

1. [Build and launch Studio](#run-from-source), then choose **Home → Open project…**. Select the folder containing your Compose file, review the detected configuration, and choose **Run project**.
2. Open **Containers** to see the project’s services. Select a container to read its logs or browse its files.
3. From the same project folder, check the services in your terminal. The explicit context sends the command to Studio’s engine.

```sh
docker --context smol compose ps
```

## Run a Linux machine

1. Choose **Machines → New machine → On this computer**. Name it `dev`, keep **None (bare Linux)**, and click **Create machine**.
2. Select `dev` and click **Start**. Once **Running**, open **Console**, enter `uname -a`, and click **Run**. Expect the guest kernel and `Exit status: 0`.
3. Click **Stop** when finished. Closing Studio leaves the VM running.

![Running dev VM with uname -a output in Console](assets/machine-console.png)

## Smol Cloud

Under **Machines → New machine**, choose **Connect your account** to sign in, then **In Smol Cloud** to create a VM.

## Use Studio with a coding agent

Shell agents can use the CLIs directly. Run the Docker commands in a Compose project with the `smol` context configured. The last command requires a running VM named `dev`.

```sh
docker --context smol compose up -d
docker --context smol compose logs --tail 50
smol machine exec --name dev -- uname -a
```

**Optional MCP.** For access to Studio’s saved projects and transfers, choose **Settings → Runtime → Agent tools → Copy agent configuration**. Paste it into your MCP client and keep Studio open.

## Development

Studio is written in Rust with egui and wgpu. CI builds and tests the desktop app on Linux, macOS, and Windows. From the repository root, run the same formatting, lint, and Rust test commands used in [desktop CI](.github/workflows/studio.yml).

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

[Smol documentation](https://www.smolmachines.com/docs/) · [smol CLI and SDKs](https://github.com/smol-machines/smol) · [smolvm runtime](https://github.com/smol-machines/smolvm)
