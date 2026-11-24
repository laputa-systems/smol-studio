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


def publish(paths, output):
    tables = {"trials": [], "samples": [], "processes": []}
    for path in paths:
        app = {"D": "Docker Desktop", "S": "Smol Studio", "O": "OrbStack"}.get(path.name[:1])
        if app is None or not path.is_dir():
            raise ValueError(f"Expected a D, S or O trial directory: {path}")
        phases = list(trial(path))
        if not phases:
            raise ValueError(f"No benchmark samples in {path}")
        for row in phases:
            phase = row["phase"]
            prefix = {"trial": path.name, "app": app, "phase": phase}
            tables["trials"].append({**prefix, **row})
            samples = load(path / (phase + ".csv"))
            tables["samples"].extend({**prefix, **r} for r in samples)
            processes = load(path / (phase + ".processes.csv"))
            tables["processes"].extend({**prefix, **r} for r in processes)
    output.mkdir(parents=True, exist_ok=True)
    for name, rows in tables.items():
        with (output / (name + ".csv")).open("w", newline="") as f:
            writer = csv.DictWriter(f, fieldnames=rows[0], lineterminator="\n")
            writer.writeheader()
            writer.writerows(rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("paths", nargs="+", type=Path, help="New directories for one app, or published trials.csv")
    parser.add_argument("--publish", type=Path, help="Write combined CSVs from desktop trial directories")
    args = parser.parse_args()
    if args.publish:
        publish(args.paths, args.publish)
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
