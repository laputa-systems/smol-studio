"""Usage: python3 filesystem_host.py DOCKER_CONTEXT (start the desktop app first)."""
import json
import os
from pathlib import Path
import select
import socket
import subprocess
import sys
import tempfile
import time

IMAGE = os.environ.get("BENCH_IMAGE_PREFIX", "") + "python@sha256:900229622a576409d52f7a66b24cf441415a828d7e503b0107bf56452a4e44ac"


def run(context):
    docker = ["docker", "--context", context]
    guest = ["python", "-u", "/bench/filesystem_guest.py"]
    probe = Path(__file__).with_name("filesystem_guest.py").resolve()
    with tempfile.TemporaryDirectory(prefix="studio-fs-", dir=Path.home()) as work:
        name = Path(work).name
        volume = name + "-data"
        subprocess.run(docker + ["volume", "create", volume], check=True, stdout=subprocess.DEVNULL)
        try:
            subprocess.run(docker + ["run", "-d", "--name", name, "--platform", "linux/arm64",
                           "-p", "127.0.0.1::8080", "-v", f"{probe.parent}:/bench:ro",
                           "-v", f"{work}:/work", "-v", f"{volume}:/vol", IMAGE,
                           *guest, "serve"], check=True, stdout=subprocess.DEVNULL)
            execute = docker + ["exec", name, *guest]
            for i in range(12):
                (Path(work) / f"edit-{i}").write_text("before")
            result = json.loads(subprocess.check_output(execute + ["writes"]))
            port = subprocess.check_output(docker + ["port", name, "8080/tcp"], text=True)
            with socket.create_connection(("127.0.0.1", int(port.splitlines()[0].rsplit(":", 1)[1])), 10) as sock:
                sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                with sock.makefile("rb") as stream:
                    for i in range(12):
                        start = time.perf_counter_ns()
                        sock.sendall(b"ping\n")
                        assert stream.readline() == b"PONG\n"
                        result.setdefault("ping_ms", []).append((time.perf_counter_ns()-start)/1e6)
                        for mode in ("create", "edit", "exec_create"):
                            path = Path(work) / f"{mode}-{i}"
                            proc = None
                            try:
                                if mode == "exec_create":
                                    proc = subprocess.Popen(execute + ["watch", path.name], stdout=subprocess.PIPE)
                                    if not select.select([proc.stdout], [], [], 15)[0]:
                                        raise TimeoutError("docker exec watcher readiness")
                                    reader = proc.stdout
                                else:
                                    sock.sendall(path.name.encode() + b"\n")
                                    reader = stream
                                assert reader.readline() == b"READY\n"
                                start = time.perf_counter_ns()
                                path.write_text("changed")
                                if proc:
                                    event = proc.communicate(timeout=15)[0]
                                    if proc.returncode:
                                        raise RuntimeError("docker exec failed")
                                else:
                                    event = reader.readline()
                                ms = (time.perf_counter_ns() - start) / 1e6
                                if event not in (b"EVENT\n", b"TIMEOUT\n"):
                                    raise ValueError(event)
                                result.setdefault(mode + "_ms", []).append(ms if event == b"EVENT\n" else None)
                            finally:
                                if proc and proc.poll() is None:
                                    proc.kill()
                                    proc.wait()
            print(json.dumps({"context": context, "image": IMAGE, **result}, indent=2))
        finally:
            subprocess.run(docker + ["rm", "-f", name], stdout=subprocess.DEVNULL)
            subprocess.run(docker + ["volume", "rm", volume], check=True, stdout=subprocess.DEVNULL)


if __name__ == "__main__":
    run(sys.argv[1])
