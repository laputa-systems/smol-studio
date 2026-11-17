"""Exercise the packaged helper against owned D-Bus and encrypted keyring state."""
import argparse
import base64
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import re
import select
import subprocess
import sys
import tempfile
import threading
import time

MISSING = b"credentials not found in native keychain"
SERVER = "https://studio-test.invalid/v1/"
SECRET = "test-only-secret-\u00e9-\n-do-not-log"


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=5)


@contextmanager
def session():
    with tempfile.TemporaryDirectory(prefix="studio-helper-") as directory:
        root = Path(directory)
        env = os.environ.copy()
        for key in ["GNOME_KEYRING_CONTROL", "GNOME_KEYRING_PID", "DBUS_SESSION_BUS_ADDRESS"]:
            env.pop(key, None)
        for key in ["XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_RUNTIME_DIR", "XDG_DATA_DIRS"]:
            path = root / key
            path.mkdir(mode=0o700)
            env[key] = str(path)
        # No activation directories: never start or query the user's keyring.
        config = root / "bus.conf"
        config.write_text(f'''<busconfig><type>session</type><listen>unix:path={root}/bus</listen>
          <policy context="default"><allow send_destination="*"/><allow receive_sender="*"/>
          <allow own="*"/></policy></busconfig>''')
        bus = subprocess.Popen(["dbus-daemon", "--nofork", "--config-file=" + str(config), "--print-address=1"],
                               stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env=env)
        try:
            assert select.select([bus.stdout], [], [], 5)[0], "Owned bus did not start"
            address = bus.stdout.readline().decode().strip()
            assert address.startswith("unix:"), "Owned bus failed"
            env["DBUS_SESSION_BUS_ADDRESS"] = address
            yield root, env
        finally:
            stop(bus)


def exchange(helper, env, action, data="", success=True):
    result = subprocess.run([str(helper), action], env=env, input=data.encode(),
                            capture_output=True, timeout=35)
    assert (result.returncode == 0) == success, f"{action}: unexpected status {result.returncode}"
    assert SECRET.encode() not in result.stderr, "Secret leaked to stderr"
    if not success:
        assert SECRET.encode() not in result.stdout, "Secret leaked to error output"
    return result.stdout.strip()


def store(helper, env, username="studio"):
    exchange(helper, env, "store", json.dumps({"ServerURL": SERVER, "Username": username, "Secret": SECRET}))


def get(helper, env, username="studio"):
    result = json.loads(exchange(helper, env, "get", SERVER))
    assert result["Username"] == username and result["Secret"] == SECRET, "Credential round trip differs"


def login_requires_secure_store(helper, docker, root, env):
    class Engine(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            self.send_response(200)
            self.send_header("Api-Version", "1.53")
            self.end_headers()
            self.wfile.write(b'{"ApiVersion":"1.53"}' if self.path.endswith('/version') else b'OK')

        def do_POST(self):
            self.rfile.read(int(self.headers.get("Content-Length", "0")))
            assert self.path.endswith("/auth"), "Unexpected Docker API request"
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(b'{"Status":"Login Succeeded"}')

    config = root / "docker"
    config.mkdir()
    client_env = {k: v for k, v in env.items() if not k.startswith("DOCKER_")}
    client_env.update(DOCKER_CONFIG=str(config), PATH=str(helper.parent) + os.pathsep + env["PATH"])
    with HTTPServer(("127.0.0.1", 0), Engine) as engine:
        thread = threading.Thread(target=engine.serve_forever, daemon=True)
        thread.start()
        try:
            client_env["DOCKER_HOST"] = f"tcp://127.0.0.1:{engine.server_port}"
            result = subprocess.run([str(docker), "login", "studio-test.invalid", "--username", "studio", "--password-stdin"],
                                    input=SECRET.encode(), env=client_env, capture_output=True, timeout=35)
            assert result.returncode != 0, "Docker login accepted an unavailable secure store"
            assert b"error saving credentials" in result.stderr.lower(), "Login did not reach credential storage"
            for file in config.rglob("*"):
                if file.is_file():
                    data = file.read_bytes()
                    assert SECRET.encode() not in data and base64.b64encode(("studio:" + SECRET).encode()) not in data
                    if file.name == "config.json":
                        assert not any(auth.get("auth") or auth.get("identitytoken") for auth in json.loads(data).get("auths", {}).values())
            print("PASS real Docker login refuses plaintext fallback when the keyring is absent")
        finally:
            engine.shutdown()
            thread.join(timeout=5)
            assert not thread.is_alive()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--helper", type=Path, required=True)
    parser.add_argument("--reference-helper", type=Path)
    parser.add_argument("--reference-cache", type=Path)
    parser.add_argument("--docker", type=Path)
    args = parser.parse_args()
    args.helper = args.helper.resolve()
    if args.reference_cache:
        sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "packaging"))
        from docker_tools import cached, target
        lock = json.loads(Path(__file__).with_name("fixtures").joinpath("docker_secretservice.json").read_text())
        args.reference_helper = cached(lock["-".join(target())], args.reference_cache)
        args.reference_helper.chmod(0o700)
    with session() as (root, env):
        assert exchange(args.helper, env, "get", SERVER, False) == MISSING
        for action, data in [
            ("store", json.dumps({"ServerURL": SERVER, "Username": "studio", "Secret": SECRET})),
            ("erase", SERVER), ("list", ""),
        ]:
            assert exchange(args.helper, env, action, data, False) != MISSING
        broken = dict(env, DBUS_SESSION_BUS_ADDRESS="unix:path=" + str(root / "missing-bus"))
        assert exchange(args.helper, broken, "get", SERVER, False) != MISSING
        assert exchange(args.helper, env, "store", "invalid " + SECRET, False) != MISSING
        assert exchange(args.helper, env, "get", "x" * (1024 * 1024 + 1), False) != MISSING
        print("PASS absent service permits anonymous lookup; writes, bus failures and invalid input fail")
        if args.docker:
            login_requires_secure_store(args.helper, args.docker.resolve(), root, env)

        control = root / "control"
        control.mkdir(mode=0o700)
        daemon = subprocess.Popen([
            env.get("STUDIO_TEST_KEYRING_DAEMON", "gnome-keyring-daemon"), "--foreground", "--unlock",
            "--components=secrets", "--control-directory", str(control),
        ], env=env, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            daemon.stdin.write(b"owned-test-password\n")
            daemon.stdin.close()
            deadline = time.monotonic() + 10
            while True:
                ready = subprocess.run([
                    "dbus-send", "--session", "--dest=org.freedesktop.DBus", "--type=method_call",
                    "--print-reply", "/org/freedesktop/DBus", "org.freedesktop.DBus.NameHasOwner",
                    "string:org.freedesktop.secrets",
                ], env=env, capture_output=True, timeout=2)
                if ready.returncode == 0 and b"boolean true" in ready.stdout:
                    break
                assert daemon.poll() is None and time.monotonic() < deadline, "Owned keyring did not start"
                time.sleep(0.1)
            assert exchange(args.helper, env, "get", SERVER, False) == MISSING
            store(args.helper, env)
            get(args.helper, env)
            store(args.helper, env, "replacement")
            get(args.helper, env, "replacement")
            assert json.loads(exchange(args.helper, env, "list")) == {SERVER: "replacement"}
            exchange(args.helper, env, "erase", SERVER)
            assert exchange(args.helper, env, "get", SERVER, False) == MISSING
            assert json.loads(exchange(args.helper, env, "list")) == {}
            print("PASS encrypted store/get, account replacement, list and erase")
            if args.reference_helper:
                reference = args.reference_helper.resolve()
                store(reference, env)
                get(args.helper, env)
                exchange(args.helper, env, "erase", SERVER)
                assert exchange(reference, env, "get", SERVER, False) == MISSING
                store(args.helper, env)
                get(reference, env)
                exchange(reference, env, "erase", SERVER)
                assert exchange(args.helper, env, "get", SERVER, False) == MISSING
                print("PASS Docker helper reads and removes Smol entries, and Smol reads and removes Docker entries")
            store(args.helper, env)
            alias = subprocess.check_output([
                "gdbus", "call", "--session", "--dest", "org.freedesktop.secrets",
                "--object-path", "/org/freedesktop/secrets", "--method", "org.freedesktop.Secret.Service.ReadAlias", "default",
            ], env=env, timeout=5, text=True)
            path = re.search(r"'(/org/freedesktop/secrets/[^']+)'", alias).group(1)
            subprocess.run([
                "gdbus", "call", "--session", "--dest", "org.freedesktop.secrets",
                "--object-path", "/org/freedesktop/secrets", "--method", "org.freedesktop.Secret.Service.Lock", f"['{path}']",
            ], env=env, check=True, capture_output=True, timeout=5)
            assert exchange(args.helper, env, "get", SERVER, False) != MISSING
            assert exchange(args.helper, env, "store", json.dumps({"ServerURL": SERVER, "Username": "studio", "Secret": SECRET}), False) != MISSING
            print("PASS locked credentials remain an error, never anonymous or plaintext")
            for file in root.rglob("*"):
                if file.is_file():
                    assert SECRET.encode() not in file.read_bytes(), "Secret written to plaintext file"
        finally:
            stop(daemon)


if __name__ == "__main__":
    main()
