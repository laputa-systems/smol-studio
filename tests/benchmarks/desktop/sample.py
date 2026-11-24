"""Sample one running macOS desktop app during a shell command. See benchmarks/docker-desktop.md."""

import argparse
import csv
import ctypes
import os
import subprocess
import sys
import threading
import time
from pathlib import Path


def snapshot(app, read_metrics, preexisting, roles):
    output = subprocess.check_output(["ps", "-axwwo", "pid=,ppid=,comm="], text=True)
    processes = {}
    for line in output.splitlines():
        fields = line.strip().split(None, 2)
        if len(fields) == 3:
            pid, parent, executable = fields
            processes[int(pid)] = (int(parent), executable)

    if app == "studio":
        paths = ("/Smol Studio.app/", "/smolvm-bin", "/smolvm-boot", "/smol-bin", "/smol-studio")
    elif app == "orbstack":
        paths = ("/OrbStack.app/",)
    else:
        paths = ("/Docker.app/", "/com.docker.vmnetd", "/com.apple.Virtualization.VirtualMachine")

    selected = {pid for pid, (_, name) in processes.items() if any(s in name for s in paths)}
    while True:
        children = {pid for pid, (parent, _) in processes.items() if parent in selected}
        if children <= selected:
            break
        selected.update(children)

    # A CLI installed inside an app bundle is still a benchmark client.
    clients = {os.getpid()}
    while True:
        children = {pid for pid, (parent, _) in processes.items() if parent in clients}
        if children <= clients:
            break
        clients.update(children)
    selected -= clients
    selected = {pid for pid in selected if (pid, processes[pid][1]) not in preexisting}

    result = {}
    for pid in selected:
        counters = (ctypes.c_uint64 * 4)()
        name = Path(processes[pid][1]).name
        if read_metrics(pid, counters) != 0:
            if name == "com.docker.vmnetd":
                continue
            try:
                os.kill(pid, 0)
            except ProcessLookupError:
                continue
            raise RuntimeError(f"Cannot read counters for {name} (PID {pid})")
        if name == "smol-studio":
            key = (pid, counters[0])
            if key not in roles:
                args = subprocess.run(["ps", "-p", str(pid), "-o", "command="],
                                      capture_output=True, text=True, check=False).stdout
                roles[key] = "smol-studio (bind watcher)" if "--watch-container-mounts " in args else name
            name = roles[key]
        result[pid, counters[0]] = (name, *list(counters)[1:])
    ui = {"studio": "smol-studio", "docker": "Docker Desktop", "orbstack": "OrbStack"}[app]
    if app == "orbstack" and not any(row[0] == "OrbStack Helper" for row in result.values()):
        raise RuntimeError("Missing OrbStack VM helper")
    if not any(row[0] == ui for row in result.values()):
        raise RuntimeError(f"Missing desktop process: {ui}")
    return time.monotonic(), result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--interval", type=float, default=0.5, help="Seconds between snapshots")
    parser.add_argument("--processes", type=Path, help="Write per-executable counters")
    parser.add_argument("app", choices=("studio", "docker", "orbstack"))
    parser.add_argument("command", nargs="+", help="Command to measure, e.g. sleep 30")
    args = parser.parse_args()
    if args.interval <= 0:
        parser.error("The sample interval must be positive")
    library = ctypes.CDLL(str(Path(__file__).with_name("metrics.dylib").resolve()))
    read_metrics = library.read_metrics
    read_metrics.argtypes = [ctypes.c_int, ctypes.POINTER(ctypes.c_uint64)]
    # Detached Docker helpers may outlive earlier Desktop sessions. Only
    # subtract the specific processes recorded before launching this session.
    preexisting = set()
    if baseline := os.environ.get("SMOL_BENCH_BASELINE"):
        for line in Path(baseline).read_text().splitlines():
            pid, name = line.strip().split(None, 1)
            preexisting.add((int(pid), name))
    roles = {}
    samples = [snapshot(args.app, read_metrics, preexisting, roles)]
    stop = threading.Event()
    errors = []

    def poll():
        while not stop.wait(args.interval):
            try:
                samples.append(snapshot(args.app, read_metrics, preexisting, roles))
            except Exception as error:
                errors.append(error)
                return

    worker = threading.Thread(target=poll)
    worker.start()
    try:
        subprocess.run(args.command, stdout=sys.stderr, check=True)
    finally:
        stop.set()
        worker.join()
    if errors:
        raise errors[0]
    samples.append(snapshot(args.app, read_metrics, preexisting, roles))

    writer = csv.writer(sys.stdout)
    writer.writerow(["elapsed_s", "processes", "footprint_bytes", "cpu_delta_ns", "cpu_energy_delta_nJ"])
    groups = {}
    previous = {}
    for t, current in samples:
        common = current.keys() & previous.keys()
        writer.writerow([
            t - samples[0][0], len(current), sum(p[2] for p in current.values()),
            sum(current[k][1] - previous[k][1] for k in common),
            sum(current[k][3] - previous[k][3] for k in common),
        ])
        for key, (name, cpu, memory, energy) in current.items():
            totals = groups.setdefault(name, [0, 0, 0])
            totals[0] += memory
            if key in common:
                totals[1] += cpu - previous[key][1]
                totals[2] += energy - previous[key][3]
        previous = current
    if args.processes:
        with args.processes.open("x") as output:
            grouped = csv.writer(output)
            grouped.writerow(["executable", "mean_footprint_MiB", "cpu_ns", "cpu_energy_nJ"])
            for name, (memory, cpu, energy) in sorted(groups.items()):
                grouped.writerow([name, memory / len(samples) / 2**20, cpu, energy])


if __name__ == "__main__":
    main()
