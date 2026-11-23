import ctypes
import json
import os
from pathlib import Path
import select
import socket
import socketserver
import struct
import sys
import time

EVENT_HEADER = struct.Struct("iIII")
MASK = 0x2 | 0x8 | 0x80 | 0x100  # modify, close-write, moved-to, create


def watch(name, reply):
    libc = ctypes.CDLL(None, use_errno=True)
    fd = libc.inotify_init1(os.O_NONBLOCK)
    if fd < 0:
        raise OSError(ctypes.get_errno(), "inotify_init1")
    try:
        if libc.inotify_add_watch(fd, b"/work", MASK) < 0:
            raise OSError(ctypes.get_errno(), "inotify_add_watch")
        reply(b"READY\n")
        deadline = time.monotonic() + 5
        while select.select([fd], [], [], max(0, deadline - time.monotonic()))[0]:
            events = os.read(fd, 65536)
            offset = 0
            while offset < len(events):
                _, mask, _, length = EVENT_HEADER.unpack_from(events, offset)
                offset += EVENT_HEADER.size
                filename = events[offset:offset + length].rstrip(b"\0")
                offset += length
                if filename == name and mask & MASK:
                    reply(b"EVENT\n")
                    return
        reply(b"TIMEOUT\n")
    finally:
        os.close(fd)


class Handler(socketserver.StreamRequestHandler):
    def handle(self):
        self.request.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        for line in self.rfile:
            if line == b"ping\n":
                self.wfile.write(b"PONG\n")
            else:
                watch(line.rstrip(), self.wfile.write)


def write_trials():
    paths = [Path(p) for p in ("/work/writes", "/vol/writes", "/local-writes")]
    result = {str(p): [] for p in paths}
    data = b"x" * 1024
    for p in paths:
        p.mkdir(exist_ok=True)
    for i in range(10):
        for p in paths[i % 3:] + paths[:i % 3]:
            start = time.perf_counter_ns()
            for j in range(1000):
                (p / f"{j}.txt").write_bytes(data)
            if i:
                result[str(p)].append((time.perf_counter_ns() - start) / 1e6)
    mounts = {}
    for line in Path("/proc/self/mountinfo").read_text().splitlines():
        fields, info = line.split(" - ", 1)
        path = fields.split()[4]
        if path in ("/", "/vol", "/work"):
            mounts[path] = info.split()[0]
    print(json.dumps({"overwrite_ms": result, "filesystems": mounts}))


if __name__ == "__main__":
    if sys.argv[1] == "serve":
        with socketserver.TCPServer(("", 8080), Handler) as server:
            server.serve_forever()
    elif sys.argv[1] == "watch":
        watch(os.fsencode(sys.argv[2]), lambda msg: os.write(1, msg))
    elif sys.argv[1] == "writes":
        write_trials()
