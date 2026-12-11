#!/usr/bin/env python3
"""Quarantine explicitly reviewed native LocalFileSystem staging siblings offline.

No permanent deletion, wildcard selection, age rule, or automatic retry.
Requires an independently established exclusive offline maintenance window.
"""
import argparse
import hashlib
import hmac
import importlib.util
import json
import os
from pathlib import Path
import stat
import sys
from contextlib import contextmanager

_SPEC = importlib.util.spec_from_file_location(
    "local_inventory", Path(__file__).with_name("local-storage-inventory.py")
)
_inventory = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(_inventory)
MAX_ITEMS = 1000
MAX_PLAN_BYTES = 4 * 1024 * 1024


def identity(info):
    return {
        "device": info.st_dev, "inode": info.st_ino, "mode": info.st_mode,
        "uid": info.st_uid, "gid": info.st_gid, "size": info.st_size,
        "mtime_ns": info.st_mtime_ns, "ctime_ns": info.st_ctime_ns,
        "links": info.st_nlink,
    }


def directory_identity(info):
    return {k: identity(info)[k] for k in ("device", "inode", "mode", "uid", "gid")}


@contextmanager
def roots(root, quarantine):
    if sys.platform != "linux":
        raise ValueError("quarantine supports Linux only")
    # open_root refuses aliases via symlinks, dot components and unsafe roots.
    source = _inventory.open_root(root)
    try:
        target = _inventory.open_root(quarantine)
        try:
            a, b = os.fstat(source), os.fstat(target)
            if a.st_dev != b.st_dev:
                raise ValueError("quarantine must be on the same filesystem")
            if (a.st_dev, a.st_ino) == (b.st_dev, b.st_ino):
                raise ValueError("quarantine and storage roots must be distinct")
            if root.startswith(quarantine + "/") or quarantine.startswith(root + "/"):
                raise ValueError("quarantine must be outside the storage root and not its ancestor")
            if b.st_mode & 0o077 or b.st_uid != os.geteuid():
                raise ValueError("quarantine must be private and owned by the operator")
            yield source, target
        finally:
            os.close(target)
    finally:
        os.close(source)


@contextmanager
def candidate(root_fd, path):
    if not isinstance(path, str):
        raise ValueError("candidate must be a relative string")
    parts = path.split("/")
    if len(parts) > 129 or any(x in ("", ".", "..") for x in parts):
        raise ValueError(f"invalid candidate path: {path!r}")
    if not _inventory.STAGING_NAME.fullmatch(parts[-1]):
        raise ValueError(f"not a native staging-shaped filename: {path!r}")
    fd = os.dup(root_fd)
    try:
        root_dev = os.fstat(root_fd).st_dev
        for name in parts[:-1]:
            child = os.open(name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC, dir_fd=fd)
            os.close(fd)
            fd = child
            info = os.fstat(fd)
            if info.st_dev != root_dev or info.st_mode & 0o022:
                raise ValueError(f"unsafe candidate parent: {path!r}")
        info = os.stat(parts[-1], dir_fd=fd, follow_symlinks=False)
        if not stat.S_ISREG(info.st_mode) or info.st_dev != root_dev or info.st_nlink != 1:
            raise ValueError(f"candidate is not a same-device, single-link regular file: {path!r}")
        yield fd, parts[-1], identity(info)
    finally:
        os.close(fd)


def make_plan(root, quarantine, paths):
    if not 1 <= len(paths) <= MAX_ITEMS or len(set(paths)) != len(paths):
        raise ValueError("select 1–1000 distinct exact candidate paths")
    with roots(root, quarantine) as (source, target):
        items = []
        for index, path in enumerate(paths):
            with candidate(source, path) as (parent, _, info):
                items.append({
                    "path": path, "identity": info,
                    "parent": directory_identity(os.fstat(parent)),
                    "destination": f"{index + 1:04d}.staging",
                })
        if os.listdir(target):
            raise ValueError("quarantine directory must be empty")
        return {
            "version": 1, "storage_root": root, "quarantine_root": quarantine,
            "storage_identity": directory_identity(os.fstat(source)),
            "quarantine_identity": directory_identity(os.fstat(target)),
            "items": items,
        }


def validate_plan(plan):
    if not isinstance(plan, dict) or plan.get("version") != 1:
        raise ValueError("unsupported quarantine plan")
    items = plan["items"]
    if not isinstance(items, list) or not 1 <= len(items) <= MAX_ITEMS:
        raise ValueError("invalid quarantine plan item count")
    paths = [row["path"] for row in items]
    if len(set(paths)) != len(paths):
        raise ValueError("duplicate candidate paths")
    for index, row in enumerate(items):
        if row["destination"] != f"{index + 1:04d}.staging":
            raise ValueError("invalid quarantine destination")
    return items


def require_current(parent, current, row):
    if current != row["identity"] or directory_identity(os.fstat(parent)) != row["parent"]:
        raise ValueError(f"candidate or parent drift: {row['path']!r}")


def sync_directory_chain(fd):
    """Persist the quarantine directory's entry before removing a source name."""
    current = os.dup(fd)
    try:
        device = os.fstat(current).st_dev
        while True:
            info = os.fstat(current)
            os.fsync(current)
            parent = os.open("..", os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC, dir_fd=current)
            try:
                parent_info = os.fstat(parent)
                if parent_info.st_dev != device or parent_info.st_ino == info.st_ino:
                    return
                os.close(current)
                current = parent
                parent = None
            finally:
                if parent is not None:
                    os.close(parent)
    finally:
        os.close(current)


def apply_plan(plan):
    items = validate_plan(plan)
    with roots(plan["storage_root"], plan["quarantine_root"]) as (source, target):
        if directory_identity(os.fstat(source)) != plan["storage_identity"] or directory_identity(os.fstat(target)) != plan["quarantine_identity"]:
            raise ValueError("storage or quarantine root identity changed")
        if os.listdir(target):
            raise ValueError("quarantine is not empty; inspect prior outcome, do not retry")
        # Preflight every selected file before moving any.
        for row in items:
            with candidate(source, row["path"]) as (parent, _, info):
                require_current(parent, info, row)
        # Quarantine may have been mkdir'ed just before planning. Its
        # ancestor entries must be durable before any source name is removed.
        sync_directory_chain(target)
        moved = []
        for row in items:
            with candidate(source, row["path"]) as (parent, name, info):
                require_current(parent, info, row)
                destination = row["destination"]
                # Persist file data first; then publish a non-overwriting
                # hard link in private quarantine and sync its directory.
                fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC, dir_fd=parent)
                try:
                    if identity(os.fstat(fd)) != info:
                        raise ValueError("candidate changed before sync")
                    os.fsync(fd)
                    os.link(name, destination, src_dir_fd=parent, dst_dir_fd=target, follow_symlinks=False)
                    os.fsync(target)
                    linked = identity(os.stat(destination, dir_fd=target, follow_symlinks=False))
                    current = identity(os.stat(name, dir_fd=parent, follow_symlinks=False))
                    # Linking changes ctime and nlink, not the other identity fields.
                    expected = dict(info, links=2)
                    expected.pop("ctime_ns")
                    if linked != current or linked != identity(os.fstat(fd)) or {k: v for k, v in linked.items() if k != "ctime_ns"} != expected:
                        raise ValueError("candidate changed after quarantine link; preserve both names")
                    # Linux offers no compare-and-unlink by inode. Exclusive
                    # maintenance is required across this entire operation.
                    os.unlink(name, dir_fd=parent)
                    os.fsync(parent)
                    if os.fstat(fd).st_nlink != 1:
                        raise ValueError("unexpected link count after quarantine")
                finally:
                    os.close(fd)
                moved.append({"path": row["path"], "destination": destination})
        return {"quarantined": moved, "permanently_deleted": False}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    plan = sub.add_parser("plan")
    plan.add_argument("--root", required=True)
    plan.add_argument("--quarantine", required=True)
    plan.add_argument("--path", action="append", required=True)
    apply = sub.add_parser("apply")
    apply.add_argument("--plan", required=True)
    apply.add_argument("--confirm-plan-sha256", required=True)
    apply.add_argument("--backup-verified", action="store_true", required=True)
    for command in (plan, apply):
        command.add_argument("--exclusive-offline", action="store_true", required=True)
    args = parser.parse_args()
    try:
        if args.action == "plan":
            report = make_plan(args.root, args.quarantine, args.path)
            raw = (json.dumps(report, ensure_ascii=True, indent=2, sort_keys=True) + "\n").encode("ascii")
            if len(raw) > MAX_PLAN_BYTES:
                raise ValueError("plan exceeds size bound")
            sys.stdout.buffer.write(raw)
            print(f"plan sha256: {hashlib.sha256(raw).hexdigest()}", file=sys.stderr)
        else:
            with open(args.plan, "rb") as handle:
                raw = handle.read(MAX_PLAN_BYTES + 1)
            if len(raw) > MAX_PLAN_BYTES:
                raise ValueError("plan exceeds size bound")
            if not hmac.compare_digest(hashlib.sha256(raw).hexdigest(), args.confirm_plan_sha256):
                raise ValueError("reviewed plan digest mismatch")
            report = apply_plan(json.loads(raw))
            print(json.dumps(report, ensure_ascii=True, indent=2))
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(f"{args.action} failed: {error}; preserve evidence and inspect both roots before any retry", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
