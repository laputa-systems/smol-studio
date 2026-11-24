"""Run inside a fresh container with an empty named volume mounted at /vol."""
import json
import os
from pathlib import Path
import time

payload = b"x" * 1024
paths = [Path("/vol") / f"{n}.txt" for n in range(1000)]
for path in paths:
    path.write_bytes(payload)

samples = {"truncate_ms": [], "keep_size_ms": []}
cases = [("truncate_ms", os.O_TRUNC), ("keep_size_ms", 0)]
for trial in range(10):
    for name, flag in (cases if trial % 2 == 0 else reversed(cases)):
        start = time.perf_counter_ns()
        for path in paths:
            fd = os.open(path, os.O_WRONLY | flag)
            try:
                if os.write(fd, payload) != len(payload):
                    raise IOError("incomplete write")
            finally:
                os.close(fd)
        elapsed_ms = (time.perf_counter_ns() - start) / 1e6
        if trial:
            samples[name].append(elapsed_ms)

assert all(path.read_bytes() == payload for path in paths)
print(json.dumps(samples, indent=2))
