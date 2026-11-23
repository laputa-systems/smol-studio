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


def snapshot(app, read_metrics):
    output = subprocess.check_output(["ps", "-axwwo", "pid=,ppid=,comm="], text=True)
    processes = {}
    for line in output.splitlines():
        fields = line.strip().split(None, 2)
        if len(fields) == 3:
            pid, parent, executable = fields
            processes[int(pid)] = (int(parent), executable)

    if app == "studio":
        paths = ("/Smol Studio.app/", "/smolvm-bin", "/smolvm-boot", "/smol-bin", "/smol-studio")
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
        result[pid, counters[0]] = (name, *list(counters)[1:])
    ui = "smol-studio" if app == "studio" else "Docker Desktop"
    if not any(row[0] == ui for row in result.values()):
        raise RuntimeError(f"Missing desktop process: {ui}")
    return time.monotonic(), result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", choices=("studio", "docker"))
    parser.add_argument("command", nargs="+", help="Command to measure, e.g. sleep 30")
    args = parser.parse_args()
    library = ctypes.CDLL(str(Path(__file__).with_name("metrics.dylib").resolve()))
    read_metrics = library.read_metrics
    read_metrics.argtypes = [ctypes.c_int, ctypes.POINTER(ctypes.c_uint64)]
    samples = [snapshot(args.app, read_metrics)]
    stop = threading.Event()
    errors = []

    def poll():
        while not stop.wait(0.5):
            try:
                samples.append(snapshot(args.app, read_metrics))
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
    samples.append(snapshot(args.app, read_metrics))

    writer = csv.writer(sys.stdout)
    writer.writerow(["elapsed_s", "processes", "footprint_bytes", "cpu_delta_ns", "cpu_energy_delta_nJ"])
    previous = {}
    for t, current in samples:
        common = current.keys() & previous.keys()
        writer.writerow([
            t - samples[0][0], len(current), sum(p[2] for p in current.values()),
            sum(current[k][1] - previous[k][1] for k in common),
            sum(current[k][3] - previous[k][3] for k in common),
        ])
        previous = current


if __name__ == "__main__":
    main()
