#!/usr/bin/env python3
"""Trace a Linux test process tree in memory. Never print trace paths or payloads."""
import collections
import os
import platform
import re
import resource
import subprocess
import sys

OPEN = {"open", "openat", "openat2"}
WRITES = {"write", "writev", "pwrite64", "pwritev", "pwritev2"}
UNSUPPORTED = {
    "creat", "truncate", "ftruncate", "rename", "renameat", "renameat2",
    "link", "linkat", "copy_file_range", "sendfile", "splice", "vmsplice",
    "io_setup", "io_submit", "io_uring_setup", "io_uring_enter", "io_uring_register",
}
CALLS = OPEN | WRITES | UNSUPPORTED | {"mmap"}
CALL_RE = re.compile(rb"^\s*(?:\d+\s+)?(\w+)\((.*)\)\s+=\s+(.+)$")
OPEN_FOR_WRITE = re.compile(rb"\bO_(?:WRONLY|RDWR|CREAT|TRUNC|APPEND|TMPFILE)\b")
VOLATILE = re.compile(rb"\d+<(?:pipe:\[\d+\]|socket:\[\d+\]|anon_inode:\[eventfd\]|/dev/null)>,")


def inspect(line):
    """Return the syscall category to flag. Unknown records fail closed."""
    match = CALL_RE.fullmatch(line.strip())
    if not match:
        return "unrecognized"
    name = match.group(1).decode("ascii")
    args, result = match.group(2, 3)
    if name in OPEN:
        if OPEN_FOR_WRITE.search(args) and not re.fullmatch(rb"\d+</dev/null>", result):
            return "writable-open"
    elif name in WRITES:
        if not VOLATILE.match(args):
            return "unknown-or-persistent-fd"
    elif name == "mmap":
        if b"MAP_SHARED" in args and b"PROT_WRITE" in args and b"MAP_ANONYMOUS" not in args:
            return "writable-shared-map"
    else:
        return name if name in UNSUPPORTED else "unrecognized"
    return None


def main(argv):
    if platform.system() != "Linux" or platform.machine() != "x86_64" or not argv:
        sys.exit("Usage on Linux x86-64  python3 tools/qa/check_writes.py PROGRAM [ARGS...]")
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    # No persistent trace file. Restrict decoded strings even in the in-memory pipe.
    reader, writer = os.pipe()
    cmd = [
        "strace", "-f", "-qq", "-s", "0", "-y", "-e", "status=successful",
        "-e", "signal=none", "-e", "trace=" + ",".join(sorted(CALLS)),
        "-o", f"/proc/self/fd/{writer}", "--", *argv,
    ]
    counts = collections.Counter()
    observed = 0
    writes = 0
    with os.fdopen(reader, "rb") as stream:
        with subprocess.Popen(cmd, pass_fds=(writer,), stdin=subprocess.DEVNULL,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as process:
            os.close(writer)
            for record in stream:
                observed += 1
                match = CALL_RE.fullmatch(record.strip())
                if match and match.group(1).decode("ascii") in WRITES:
                    writes += 1
                issue = inspect(record)
                if issue:
                    counts[issue] += 1
    print(f"Linux process tree  {observed} traced calls, {writes} write calls, {sum(counts.values())} findings")
    if counts:
        print(" ".join(f"{key}={n}" for key, n in sorted(counts.items())))
    if process.returncode or not writes:
        print(f"Incomplete trace  status={process.returncode}", file=sys.stderr)
        return 2
    return int(bool(counts))


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
