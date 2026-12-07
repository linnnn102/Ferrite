#!/usr/bin/env python3
"""Copies programs into /bin on a Ferrite data disk.

Usage: install.py DISK PROGRAM...

Reads the file system stored on DISK (the "FERRITE1" format the kernel
saves, see kernel/src/fs.rs), adds or replaces /bin/NAME for each PROGRAM,
and writes it back. Every other file is kept. A disk without a file system
gets a new one.
"""
import os
import struct
import sys

MAGIC = b"FERRITE1"
HEADER = 16  # magic, u32 body length, u32 entry count
MAX_STORED = 1024 * 1024  # the kernel's limit
DIR, FILE = 0, 1


def load(disk):
    """The disk's entries as {path: (kind, data)}."""
    with open(disk, "rb") as f:
        head = f.read(HEADER)
        if len(head) < HEADER or head[:8] != MAGIC:
            return {"/readme.txt": (FILE, b"Welcome to Ferrite!")}
        body_length, count = struct.unpack_from("<II", head, 8)
        body = f.read(body_length)
    entries, pos = {}, 0
    for _ in range(count):
        kind, path_length = struct.unpack_from("<BH", body, pos)
        pos += 3
        path = body[pos : pos + path_length].decode()
        pos += path_length
        (data_length,) = struct.unpack_from("<I", body, pos)
        pos += 4
        entries[path] = (kind, body[pos : pos + data_length])
        pos += data_length
    return entries


def save(disk, entries):
    body = b""
    for path, (kind, data) in sorted(entries.items()):
        name = path.encode()
        body += struct.pack("<BH", kind, len(name)) + name
        body += struct.pack("<I", len(data)) + data
    stored = MAGIC + struct.pack("<II", len(body), len(entries)) + body
    if len(stored) > min(MAX_STORED, os.path.getsize(disk)):
        sys.exit(f"error: the file system ({len(stored)} bytes) doesn't fit on {disk}")
    with open(disk, "r+b") as f:
        f.write(stored)
    return len(stored)


def main():
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    disk, programs = sys.argv[1], sys.argv[2:]
    entries = load(disk)
    if entries.get("/bin", (DIR,))[0] != DIR:
        sys.exit("error: /bin on the disk is a file, not a directory")
    entries["/bin"] = (DIR, b"")
    for program in programs:
        with open(program, "rb") as f:
            entries["/bin/" + os.path.basename(program)] = (FILE, f.read())
    size = save(disk, entries)
    names = ", ".join(os.path.basename(p) for p in programs)
    print(f"installed {names} into /bin on {disk} ({size} bytes stored)")


if __name__ == "__main__":
    main()
