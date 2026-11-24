"""Usage: python3 named_volume_host.py DOCKER_CONTEXT"""
import json
import os
from pathlib import Path
import subprocess
import sys
import time
import uuid

IMAGE = os.environ.get("BENCH_IMAGE_PREFIX", "") + "python@sha256:900229622a576409d52f7a66b24cf441415a828d7e503b0107bf56452a4e44ac"


def run(context):
    def docker(*args, **kwargs):
        return subprocess.check_output(["docker", "--context", context, *args],
                                       text=True, timeout=180, **kwargs)

    volume = "studio-vol-" + uuid.uuid4().hex[:12]
    active = []
    options = ["--platform", "linux/arm64", "--network", "none", "--cpus", "1",
               "--memory", "256m", "--mount", f"type=volume,source={volume},target=/data"]
    probe = Path(__file__).with_name("named_volume_guest.py").read_text()
    verify = ('from pathlib import Path; p=Path("/data/existing"); '
              'files=list(p.iterdir()); assert len(files)==1000; '
              'assert all(f.read_bytes()==bytes([9])*1024 for f in files)')
    docker("volume", "create", volume)
    try:
        writer = docker("run", "-d", *options, IMAGE, "sleep", "900").strip()
        active.append(writer)
        result = json.loads(docker("exec", "-i", writer, "python", "-", input=probe))
        peer = docker("run", "-d", *options, IMAGE, "sleep", "900").strip()
        active.append(peer)
        docker("exec", peer, "python", "-c", verify)
        docker("exec", peer, "sh", "-ec", "printf peer >/data/marker")
        check_marker = 'test "$(cat /data/marker)" = peer'
        docker("exec", writer, "sh", "-ec", check_marker)
        for container in active.copy():
            docker("rm", "-f", container)
            active.remove(container)
        docker("run", "--rm", *options, IMAGE, "python", "-c", verify)
        docker("run", "--rm", *options, IMAGE, "sh", "-ec", check_marker)
        return dict(image=IMAGE, shared=True, persisted=True, **result)
    finally:
        run_failed = sys.exc_info()[0] is not None
        cleanup_error = None
        pending = [("rm", "-f", name) for name in active] + [("volume", "rm", volume)]
        for command in pending:
            for attempt in range(3):
                try:
                    docker(*command, stderr=subprocess.PIPE)
                    break
                except subprocess.CalledProcessError as error:
                    if any(status in error.stderr.lower() for status in
                           ("no such volume", "no such container")):
                        break
                    if attempt == 2:
                        print(f"Cleanup failed on {context}: {command}: {error.stderr}", file=sys.stderr)
                        cleanup_error = error
                    else:
                        time.sleep(1)
        if cleanup_error and not run_failed:
            raise cleanup_error


if __name__ == "__main__":
    print(json.dumps(run(sys.argv[1]), indent=2))
