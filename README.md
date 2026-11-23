<p align="center">
  <img src="assets/brand-mark.png" alt="Smol Studio" width="80">
</p>

<p align="center">
  <a href="https://github.com/smol-machines/smol-studio/actions/workflows/studio.yml"><img src="https://github.com/smol-machines/smol-studio/actions/workflows/studio.yml/badge.svg?branch=main" alt="Desktop CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-Apache_2.0-blue.svg" alt="Apache 2.0 license"></a>
  <a href="https://discord.gg/E5r8rEWY9J"><img src="https://img.shields.io/badge/Discord-Join-5865F2?logo=discord&amp;logoColor=white" alt="Join the Smol community on Discord"></a>
</p>

# Smol Studio

**A Docker Desktop replacement for running containers and Linux VMs, designed to keep CPU and memory use low and extend laptop battery life.** On macOS and Linux, open your existing Compose project, import containers from Docker Desktop, and keep using the Docker CLI.

**Built for coding agents.** Agents with shell access can run Compose projects, read container logs, and manage Linux VMs directly with the Docker and Smol CLIs. [Use Studio with a coding agent](#use-studio-with-a-coding-agent)

![Smol Studio with the local dev machine running and its Console showing the Linux guest kernel](assets/machine-console.png)

## Run your Compose project

1. [Build and launch Studio](#run-from-source), then choose **Home → Open project…**. Select the folder containing your Compose file, review the detected configuration, and choose **Run project**.
2. Open **Containers** to see the project’s services. Select a container to read its logs or browse its files.
3. From the same project folder, check the services in your terminal. The explicit context sends the command to Studio’s engine.

```sh
docker --context smol compose ps
```

## Bring your work from Docker Desktop

If you need the data in an existing container, choose **Home → Import from Docker Desktop…**. Select the containers and review the plan. Confirming the import stops the selected originals, copies their writable files and local volumes, and verifies the volume contents and ownership.

Start the copies from **Containers** when you’re ready. The original containers and volumes stay in Docker Desktop. Host-mounted folders stay on your computer.

## See what uses resources

Open **Activity Monitor** to see CPU use, memory, and disk I/O. On Apple Silicon laptops, **Battery equiv.** estimates the CPU energy used by a process as a percentage of a full charge. Activity Monitor starts sampling when you first open it and switches to a 30-second interval when you leave the view.

To compare Studio with Docker Desktop on your laptop, run the same Compose project in each, one runtime at a time. Compare total host memory and CPU after the services settle. For battery life, repeat the same unplugged workload at the same screen brightness and measure the change in charge over the same interval.

## Run from source

Install Rust 1.95 or later and the [Smol CLI bundle](https://github.com/smol-machines/smol#cli) for your host. The bundle provides the `smol` command and the engine Studio uses to run local machines.

For the bare Linux machine walkthrough below on **Linux x86_64**, use the [Smol CLI v1.35.0 bundle](https://github.com/smol-machines/smol/releases/download/v1.35.0/smol-1.35.0-linux-x86_64.tar.gz). Extract the archive, add its directory to your `PATH`, and run `smol --version` to confirm. With the standalone v1.36.1 bundle, the VM boot process exited before the guest agent was ready during testing on Linux x86_64.

Source builds also need a Studio-compatible `smolvm` engine, Docker CLI, and Compose plugin for container workflows. The [desktop packager](packaging/package.py) bundles these tools with Studio.

On Ubuntu or Debian, install the desktop build dependencies first. Local machines also need access to `/dev/kvm`.

```sh
sudo apt-get install build-essential pkg-config cmake perl libxkbcommon-dev \
  libwayland-dev libx11-dev libvulkan-dev libfontconfig1-dev libsecret-1-0
```

```sh
git clone https://github.com/smol-machines/smol-studio.git
cd smol-studio
cargo run --locked --bin smol-studio
```

Studio finds `smol` on your `PATH`. To use a specific installation, launch with `cargo run --locked --bin smol-studio -- --cli /path/to/smol`.

## Run a Linux machine

1. Open **Machines → New machine → On this computer**.
2. Name the machine `dev`, leave **Container image** set to **None (bare Linux)**, and choose **Create machine**.
3. Select `dev`, choose **Start**, and wait for **Running**.
4. Open **Console**, type `uname -a` into **Run a command**, and click **Run**. Under **Output**, look for the guest kernel and `Exit status: 0`, as shown below.
5. Choose **Stop** when you’re done. Closing the Studio window leaves the machine running.

![Smol Studio with the local dev machine running and its Console showing the Linux guest kernel](assets/machine-console.png)

## Smol Cloud

In **Machines → New machine**, choose **Connect your account** to sign in. Once connected, choose **In Smol Cloud** to create a remote machine. The location filter lets you switch between local and cloud machines.

## Use Studio with a coding agent

Give the agent shell access to the configured `smol` Docker context and the Smol CLI. From a Compose project directory, it can start services and inspect their logs. For a running Linux VM such as `dev`, it can execute commands inside the guest.

```sh
docker --context smol compose up -d
docker --context smol compose logs --tail 50
smol machine exec --name dev -- uname -a
```

**Optional MCP integration.** To give an agent structured access to the open desktop, including Studio’s saved project and transfer records, choose **Settings → Runtime → Agent tools → Copy agent configuration**. Add the configuration to your Model Context Protocol (MCP) client and keep Studio open while using those tools.

## Development

Studio is written in Rust with egui and wgpu. CI builds and tests the desktop app on Linux, macOS, and Windows. From the repository root, run the same formatting, lint, and Rust test commands used in [desktop CI](.github/workflows/studio.yml).

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

[Smol documentation](https://www.smolmachines.com/docs/) · [smol CLI and SDKs](https://github.com/smol-machines/smol) · [smolvm runtime](https://github.com/smol-machines/smolvm)
