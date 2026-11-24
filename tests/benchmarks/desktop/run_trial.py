"""Run one Compose benchmark trial on the open, hidden desktop app."""

import argparse
import csv
import os
import subprocess
import sys
import time
import uuid
from pathlib import Path
from urllib.request import urlopen

HERE = Path(__file__).resolve().parent
IMAGE = "smol-studio-benchmark:python-3.12-arm64"
DIGEST = "4648a8564e93a3edbb4c578fd59a8ea5a3339e72cf4246351496fbdcfdd2d767"
HASH = """import hashlib
h = hashlib.sha256()
block = b"x" * (1024 * 1024)
for _ in range(8192):
    h.update(block)
print(h.hexdigest(), flush=True)
"""


def capture(app, command, path, stderr=None):
    with path.open("x") as output:
        subprocess.run([sys.executable, str(HERE / "sample.py"), "--processes",
                        str(path.with_suffix(".processes.csv")), app, "--", *command],
                       stdout=output, stderr=stderr, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", choices=["studio", "docker", "orbstack"])
    parser.add_argument("output", type=Path, help="New trial directory")
    parser.add_argument("--empty", action="store_true", help="Measure six minutes after teardown")
    parser.add_argument("--background-containers", type=int, default=0,
                        help="Expected running containers before this test (default: zero)")
    args = parser.parse_args()
    if not (HERE / "metrics.dylib").is_file():
        parser.error("Compile resource.c first (see benchmarks/docker-desktop.md)")
    args.output.mkdir(parents=True, exist_ok=False)
    context = {"studio": "smol", "docker": "desktop-linux", "orbstack": "orbstack"}[args.app]
    cli = ["docker", "--context", context]
    count = len(subprocess.check_output([*cli, "ps", "-q"]).splitlines())
    if count != args.background_containers:
        parser.error(f"Expected {args.background_containers} running containers in {context}, found {count}")
    if args.empty:
        time.sleep(360)
        capture(args.app, ["sleep", "30"], args.output / "empty_desktop.csv")
        return

    os.environ["BENCH_IMAGE"] = IMAGE
    subprocess.run([*cli, "image", "inspect", IMAGE], stdout=subprocess.DEVNULL, check=True)
    project = "studio-bench-" + uuid.uuid4().hex[:12]
    compose = [*cli, "compose", "-p", project, "-f", str(HERE / "compose.yaml")]
    expected = (HERE / "site/ready").read_bytes()
    try:
        start = time.monotonic()
        subprocess.run([*compose, "up", "-d"], check=True, timeout=120)
        address = subprocess.check_output([*compose, "port", "web", "8080"], text=True).strip()
        deadline = time.monotonic() + 10
        while True:
            try:
                with urlopen(f"http://{address}/ready", timeout=2) as response:
                    if response.read() != expected:
                        raise ValueError("Unexpected readiness response")
                break
            except OSError:
                if time.monotonic() >= deadline:
                    raise
                time.sleep(0.1)
        ready = time.monotonic() - start
        with (args.output / "startup.csv").open("x") as f:
            writer = csv.writer(f)
            writer.writerow(["compose_to_HTTP_ready_s"])
            writer.writerow([ready])
        time.sleep(5)
        capture(args.app, ["sleep", "30"], args.output / "idle_service.csv")
        log = args.output / "hash.log"
        with log.open("x") as f:
            capture(args.app, [*compose, "exec", "-T", "web", "python", "-c", HASH],
                    args.output / "hash_8GiB.csv", stderr=f)
        if DIGEST not in log.read_text().splitlines():
            raise ValueError(f"Checksum mismatch: see {log}")
    finally:
        subprocess.run([*compose, "down", "--volumes", "--timeout", "3"], check=True)


if __name__ == "__main__":
    main()
