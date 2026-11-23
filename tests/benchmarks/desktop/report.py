"""Print median metrics from new trial directories or the checked-in trials.csv."""

import argparse
import csv
from pathlib import Path
from statistics import median

METRICS = ("median_footprint_MiB", "cpu_pct_one_core", "cpu_energy_J", "window_s",
           "compose_to_HTTP_ready_s")


def load(path):
    with path.open() as f:
        return list(csv.DictReader(f))


def trial(path):
    for phase in ("empty_desktop", "idle_service", "hash_8GiB"):
        samples = path / (phase + ".csv")
        if not samples.exists():
            continue
        rows = load(samples)
        duration = float(rows[-1]["elapsed_s"]) - float(rows[0]["elapsed_s"])
        cpu_ns = sum(int(r["cpu_delta_ns"]) for r in rows)
        energy_nj = sum(int(r["cpu_energy_delta_nJ"]) for r in rows)
        memory_bytes = median(int(r["footprint_bytes"]) for r in rows)
        yield {
            "phase": phase,
            "median_footprint_MiB": memory_bytes / 2**20,
            "cpu_pct_one_core": cpu_ns / 1e9 / duration * 100,
            "cpu_energy_J": energy_nj / 1e9,
            "window_s": duration,
            "compose_to_HTTP_ready_s": (
                load(path / "startup.csv")[0]["compose_to_HTTP_ready_s"]
                if phase == "idle_service" else ""
            ),
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("paths", nargs="+", type=Path, help="New directories for one app, or published trials.csv")
    args = parser.parse_args()
    groups = {}
    for path in args.paths:
        rows = trial(path) if path.is_dir() else load(path)
        for row in rows:
            for metric in METRICS:
                if row[metric] != "":
                    groups.setdefault((row.get("app", "selected trials"), row["phase"], metric), []).append(float(row[metric]))
    for (app, phase, metric), values in groups.items():
        print(f"{app:16} {phase:14} {metric:24} {median(values):10.5f}  (n={len(values)})")


if __name__ == "__main__":
    main()
