<p align="center">
  <img src="assets/brand-mark.png" alt="Smol Studio" width="80">
</p>

<p align="center">
  <a href="https://github.com/smol-machines/smol-studio/actions/workflows/studio.yml"><img src="https://github.com/smol-machines/smol-studio/actions/workflows/studio.yml/badge.svg?branch=main" alt="Desktop CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-Apache_2.0-blue.svg" alt="Apache 2.0 license"></a>
  <a href="https://discord.gg/E5r8rEWY9J"><img src="https://img.shields.io/badge/Discord-Join-5865F2?logo=discord&amp;logoColor=white" alt="Join the Smol community on Discord"></a>
</p>

# Smol Studio

**A native desktop app for local and cloud microVMs.** Create a Linux machine on your computer, open its console, and copy files in or out. Connect a Smol Cloud account to see remote machines alongside your local ones.

![Smol Studio with the local dev machine running and its Console showing the Linux guest kernel](assets/machine-console.png)

## Run from source

Install Rust 1.95 or later and the [Smol CLI bundle](https://github.com/smol-machines/smol#cli) for your host. The bundle provides the `smol` command and the engine Studio uses to run local machines.

For the walkthrough on **Linux x86_64**, use the [Smol CLI v1.35.0 bundle](https://github.com/smol-machines/smol/releases/download/v1.35.0/smol-1.35.0-linux-x86_64.tar.gz). Extract the archive, add its directory to your `PATH`, and run `smol --version` to confirm. With the standalone v1.36.1 bundle, the VM boot process exited before the guest agent was ready during testing on Linux x86_64.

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

## Quick start

1. Open **Machines → New machine → On this computer**.
2. Name the machine `dev`, leave **Container image** set to **None (bare Linux)**, and choose **Create machine**.
3. Select `dev`, choose **Start**, and wait for **Running**.
4. Open **Console**, type `uname -a` into **Run a command**, and click **Run**. Under **Output**, look for the guest kernel and `Exit status: 0`, as shown above.
5. Choose **Stop** when you’re done. Closing the Studio window leaves the machine running.

## Containers and images

Open **Containers** to inspect a container’s logs and browse its files. Use **Images** to choose an image to run, and **Volumes** to inspect persistent data. With the Docker CLI installed and the `smol` context configured, you can list the same local containers from your terminal.

```sh
docker --context smol ps -a
```

## Smol Cloud

In **Machines → New machine**, choose **Connect your account** to sign in. Once connected, choose **In Smol Cloud** to create a remote machine. The location filter lets you switch between local and cloud machines.

## Connect a coding agent

In **Settings → Runtime**, choose **Copy agent configuration** under **Agent tools**. Add the configuration to your Model Context Protocol (MCP) client and keep Studio open. Your agent can then list machines, read their logs, and check the progress of transfers between your computer and Smol Cloud.

## Development

Studio is written in Rust with egui and wgpu. CI builds and tests the desktop app on Linux, macOS, and Windows. From the repository root, run the same formatting, lint, and Rust test commands used in [desktop CI](.github/workflows/studio.yml).

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

[Smol documentation](https://www.smolmachines.com/docs/) · [smol CLI and SDKs](https://github.com/smol-machines/smol) · [smolvm runtime](https://github.com/smol-machines/smolvm)
