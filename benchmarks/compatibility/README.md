# Switching a development project to Studio

We tested Studio 1.0.0 on an M4 Max MacBook Pro with macOS 26.1. The macOS package includes Smol CLI and smolvm 1.36.1, Docker CLI 29.10.0, Compose 5.7.1, Buildx 0.39.0, and kubectl 1.37.2. The Docker Desktop and OrbStack controls used the same project, clients and image digests.

| Workload | Smol Studio 1.0.0 | Docker Desktop 4.56.0 | OrbStack 2.2.5 |
| --- | --- | --- | --- |
| Buildx with a dedicated BuildKit container, uncached Dockerfile COPY and RUN, load the image, run and check its contents | Passed | Passed | Passed |
| Repeat the build with the same cache, load and run the image again | Passed | Passed | Passed |
| Testcontainers starts PostgreSQL, connects through its published port, queries it, and stops the container | Passed | Passed | Passed |
| Dev Containers opens the workspace, runs its post-create command, executes in the container, and writes into the host workspace | Passed | Passed | Passed |

To repeat the container checks, run the following on a Mac with Docker CLI, Buildx, Node.js, npm, and jq. We used Node.js 26.13.1, Testcontainers 12.2.2 for PostgreSQL, and Dev Container CLI 0.91.0. The Bash runner installs the test clients in a temporary directory under your home folder. It uses a dedicated builder and removes its test containers, builder, image tag and workspace on exit. The [recorded results](results/) include the package manifest, compatibility checks, and output from the migration, VM, and Kubernetes tests.

```sh
bash benchmarks/compatibility/run.sh smol
bash benchmarks/compatibility/run.sh desktop-linux
bash benchmarks/compatibility/run.sh orbstack
```

## Differences when switching from OrbStack

| Workflow | Smol Studio 1.0.0 | OrbStack on macOS |
| --- | --- | --- |
| Run an Intel image on Apple Silicon | Enable Rosetta in a dedicated local VM. The default shared Docker workspace runs ARM64 images. | The Docker engine can run Intel images with Rosetta. [Container docs](https://docs.orbstack.dev/docker/) |
| Use a local image in Kubernetes | Build for the target cluster or import the image into it. | The cluster can use locally built Docker images immediately. [Kubernetes docs](https://docs.orbstack.dev/kubernetes/) |
| Run a Mac command from a Linux VM | Use SSH with Remote Login and an authorized key. | Prefix the command with `mac`. [Command docs](https://docs.orbstack.dev/machines/commands) |
| Open a local web service by name | Studio’s local gateway uses `*.smol.localhost`. Update bookmarks that use OrbStack names. | Compose services use `service.project.orb.local`. [Domain docs](https://docs.orbstack.dev/docker/domains) |

## Move a Compose project with database records

We imported a running two-service project from OrbStack. It had a named PostgreSQL volume, a health check, a Compose network, and an app built from a Dockerfile. The app queried the database by its Compose service name. Its check returned the same total before migration and after rebuilding in Studio. [Compose project and application check](../../tests/fixtures/orbstack-compose/)

To reproduce, start Studio’s container workspace. From the repository root, create a fresh project on the source runtime and insert two orders.

```sh
project=studio-migration-example
file=tests/fixtures/orbstack-compose/compose.yaml
docker --context orbstack compose -p "$project" -f "$file" up -d --build --wait
docker --context orbstack compose -p "$project" -f "$file" exec -T db \
  psql -X -U postgres -v ON_ERROR_STOP=1 -c \
  'CREATE TABLE orders(id int primary key, quantity int); INSERT INTO orders VALUES (1,42),(2,57);'
docker --context orbstack compose -p "$project" -f "$file" exec -T app check-orders
```

Choose **Home → Import from Docker Desktop or OrbStack… → OrbStack**. Select the project’s `app` and `db` containers, review the plan, and confirm the import. Studio stops the originals before copying their data. The import checks the volume contents and ownership. Keep the same project name when rebuilding.

```sh
docker --context smol compose -p "$project" -f "$file" up -d --build --wait
docker --context smol compose -p "$project" -f "$file" exec -T app check-orders
# Order total: 99
```

We repeated the project migration from Docker Desktop and checked the rebuilt app against its copied database there as well. The review identifies settings that need a manual migration, including privileged containers and static container IPs. Kubernetes-managed containers stay with their cluster.

## Run an Intel Linux image on Apple Silicon

On an Apple Silicon Mac with Rosetta installed, open **Machines → New machine → On this computer**, choose an image that publishes an amd64 variant and enable **Run Intel Linux binaries (Rosetta)**. Create and start the machine. In an Alpine guest, run `apk --print-arch`. The live test created the VM through Studio’s machine-creation code, started it, and observed `x86_64` from inside the guest. [Live Rosetta test](../../src/runtime.rs)

The default shared Docker workspace in Studio 1.0.0 starts without Rosetta. On the same M4 Max, it pulled the amd64 Alpine image successfully, then returned `exec format error` when starting the container. [Recorded commands and output](results/native-workflows.txt)

## Run a Mac command from Linux

Use SSH from a network-enabled VM to a Mac account that allows Remote Login. Install the OpenSSH client in the guest, authorize that VM’s public key on the Mac, and verify the Mac’s SSH host key. From Linux, run the command with your Mac’s username and reachable hostname or IP.

```sh
ssh your-user@your-mac /usr/bin/uname -s
# Darwin
ssh your-user@your-mac /usr/bin/sw_vers -productVersion
# 26.1 on the test Mac
```

Our test used a temporary SSH service and a VM-specific key restricted to these two commands. A VM can run only the commands its Mac account and authorized key permit.

## Build an image for a Kubernetes pod

With Studio’s shell tools on your PATH and the container workspace ready, run these commands from the repository root. In Studio, open **Kubernetes → New cluster**, name it `dev`, and choose **Create cluster**. Once it is ready, build and run the test image. You can also create the cluster from the terminal with `smol kubernetes create dev`. Studio builds the image with Buildx and loads it into the cluster. Use that tag in a pod with `imagePullPolicy: Never` to require the local image. A registry account and push are unnecessary.

```sh
smol-studio --build-for-kubernetes dev example/app:dev tests/fixtures/kubernetes-local-image
smol kubernetes kubeconfig dev --output "$PWD/dev-kubeconfig"
kubectl --kubeconfig "$PWD/dev-kubeconfig" run example --restart=Never \
  --image=example/app:dev --image-pull-policy=Never
kubectl --kubeconfig "$PWD/dev-kubeconfig" wait pod/example \
  --for=jsonpath='{.status.phase}'=Succeeded --timeout=90s
kubectl --kubeconfig "$PWD/dev-kubeconfig" logs example
# COPY passed
```

The test built an image containing a known file, started a fresh pod with registry pulls disabled, waited for the pod to succeed, and checked its log for the file contents. After stopping and restarting the cluster, a second pod ran the same local image and returned the same contents. Ordinary Docker builds stay in the Docker engine until you import them or build for the cluster.

## Packaging the macOS build

The paired 1.36.1 engine launches a VM subprocess with an ownership ticket. Its matching CLI must handle the same launch command when Kubernetes starts the VM. The packager probes both binaries and rejects a mismatched pair. The tested CLI was built from SDK commit `ddfaac3ef67442b2f37e1214f91fa5d4206fb990` with Studio’s [owned-boot patch](../../packaging/smol-cli-owned-boot.patch). This forwards the original ticket to the engine’s verifier.

The [Apple Silicon build instructions](../../packaging/README.md) identify the tested engine artifact and show how to verify it, build the matching CLI, and package Studio.
