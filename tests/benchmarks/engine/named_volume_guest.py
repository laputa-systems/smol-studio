"""Run in a container with a fresh Docker named volume mounted at /data."""
import json
import os
from pathlib import Path
import statistics
import time

ROOT = Path("/data")
COUNT = 1000


def write_pass(directory, trial, sync=False):
    payload = bytes([trial]) * 1024
    for i in range(100 if sync else COUNT):
        with (directory / str(i)).open("wb") as stream:
            stream.write(payload)
            if sync:
                stream.flush()
                os.fsync(stream.fileno())


def run():
    volume = next(line for line in Path("/proc/self/mountinfo").read_text().splitlines()
                  if line.split()[4] == "/data")
    results = {"filesystem": volume.split(" - ")[1].split()[0]}
    samples = {name: [] for name in ("create_ms", "overwrite_ms", "fsync_ms")}
    existing = ROOT / "existing"
    existing.mkdir()
    write_pass(existing, 0)
    modes = list(samples)
    for trial in range(10):
        fresh = ROOT / f"fresh-{trial}"
        fresh.mkdir()
        for mode in modes[trial % 3:] + modes[:trial % 3]:
            start = time.monotonic_ns()
            write_pass(fresh if mode == "create_ms" else existing, trial, mode == "fsync_ms")
            if trial:
                samples[mode].append((time.monotonic_ns() - start) / 1e6)
        for path in fresh.iterdir():
            path.unlink()
        fresh.rmdir()
    results["samples"] = samples
    results["medians_ms"] = {k: statistics.median(v) for k, v in samples.items()}
    return results


if __name__ == "__main__":
    print(json.dumps(run()))
