#!/usr/bin/env python3
"""Offline, read-only physical inventory for a trusted LocalFileSystem root.

No file contents are opened and no removal or repair operation is provided.
A staging-shaped name is a candidate, never proof of abandonment.
"""
import argparse
import json
import os
import re
import stat
import sys
from collections import defaultdict
from datetime import datetime, timezone

STAGING_NAME = re.compile(r"[^#]+#[0-9]+\Z", re.ASCII)


def open_root(path):
    # Do not resolve away links or '..' before inspecting the path.
    if not path.startswith("/") or path.startswith("//"):
        raise ValueError("root must be an absolute POSIX path")
    parts = path.split("/")[1:]
    if not parts or any(part in ("", ".", "..") for part in parts):
        raise ValueError("root must not be / or contain empty/dot components")
    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC
    fd = os.open("/", flags)
    try:
        for part in parts:
            child = os.open(part, flags, dir_fd=fd)
            os.close(fd)
            fd = child
        info = os.fstat(fd)
        if info.st_mode & 0o022:
            raise ValueError("storage root must not be group/world-writable")
        return fd
    except BaseException:
        os.close(fd)
        raise


def inventory(root, limit):
    if sys.platform != "linux":
        raise ValueError("physical inventory currently supports Linux only")
    if not 1 <= limit <= 1000:
        raise ValueError("sample limit must be between 1 and 1000")
    root_fd = open_root(root)
    totals = defaultdict(lambda: {"count": 0, "logical_bytes": 0, "allocated_bytes": 0})
    samples = defaultdict(list)
    root_info = os.fstat(root_fd)
    started = datetime.now(timezone.utc).isoformat()

    def record(category, path, info):
        total = totals[category]
        total["count"] += 1
        if stat.S_ISREG(info.st_mode):
            total["logical_bytes"] += info.st_size
            total["allocated_bytes"] += info.st_blocks * 512
        if category != "regular_file" and len(samples[category]) < limit:
            samples[category].append({
                "path": path,
                "size": info.st_size,
                "allocated_bytes": info.st_blocks * 512,
                "mtime_ns": info.st_mtime_ns,
                "device": info.st_dev,
                "inode": info.st_ino,
                "link_count": info.st_nlink,
            })

    def walk(fd, relative, depth):
        if depth > 128:
            raise ValueError("directory depth exceeds supported inventory bound")
        # Descriptor-relative lstat/open avoids following descendant symlinks.
        # Compare directory identity across lstat/open to reject replacements.
        with os.scandir(fd) as entries:
            for entry in entries:
                name = entry.name
                path = f"{relative}/{name}" if relative else name
                info = os.stat(name, dir_fd=fd, follow_symlinks=False)
                mode = info.st_mode
                if stat.S_ISLNK(mode):
                    record("symlink", path, info)
                elif info.st_dev != root_info.st_dev:
                    record("other_device", path, info)
                elif stat.S_ISDIR(mode):
                    if mode & 0o022:
                        record("writable_directory", path, info)
                        continue
                    child = os.open(name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC, dir_fd=fd)
                    try:
                        actual = os.fstat(child)
                        if (actual.st_dev, actual.st_ino, actual.st_mode) != (info.st_dev, info.st_ino, info.st_mode):
                            raise ValueError(f"directory changed during inventory: {path!r}")
                        walk(child, path, depth + 1)
                    finally:
                        os.close(child)
                elif stat.S_ISREG(mode):
                    if STAGING_NAME.fullmatch(name):
                        category = "staging_shaped_hardlink" if info.st_nlink > 1 else "staging_shaped_file"
                    elif info.st_nlink > 1:
                        category = "hardlinked_file"
                    elif "#" in name or name.startswith("."):
                        category = "unexpected_name"
                    else:
                        category = "regular_file"
                    record(category, path, info)
                else:
                    record("special_file", path, info)

    try:
        walk(root_fd, "", 0)
    finally:
        os.close(root_fd)
    return {
        "root": root,
        "started_at": started,
        "finished_at": datetime.now(timezone.utc).isoformat(),
        "sample_limit_per_category": limit,
        "totals": dict(totals),
        "samples": dict(samples),
        "skipped_subtrees": totals.get("other_device", {}).get("count", 0)
            + totals.get("writable_directory", {}).get("count", 0),
        "read_only": True,
        "deletion_authority": False,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", required=True)
    parser.add_argument("--limit", type=int, default=100)
    parser.add_argument("--offline", action="store_true", required=True,
                        help="confirm all writers are stopped and the root/mount tree is trusted")
    args = parser.parse_args()
    try:
        report = inventory(args.root, args.limit)
    except (OSError, ValueError) as error:
        print(f"inventory failed: {error}", file=sys.stderr)
        return 1
    print(json.dumps(report, ensure_ascii=True, indent=2, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
