#!/usr/bin/env python3
"""Compare stored keys with the checkout. Emit counts only, never tenant data."""

import argparse
from collections import Counter
from contextlib import closing
import json
from pathlib import Path
import sqlite3
import subprocess
import tomllib


ROOT = Path(__file__).resolve().parents[2]
PLATFORM = {
    "general": "site_name site_description site_url maintenance_mode",
    "i18n": "default_locale fallback_locale locales",
    "features": "registration_enabled email_verification search_indexing oauth_enabled "
                "invites_enabled invite_only_registration multi_tenant",
    "rate_limit": "requests_per_second burst_size enabled backend redis_key_prefix "
                  "requests_per_minute burst auth_requests_per_minute auth_burst "
                  "oauth_requests_per_minute oauth_burst trusted_auth_dimensions",
    "oauth": "enabled allow_registration providers client_secret clientSecret secret",
    "email": "enabled provider from reset_base_url smtp",
    "cache": "mode redis_host redis_port redis_password redis_db redis_url",
}
SECRET_KEYS = {"redis_password", "redis_url", "password", "client_secret", "clientSecret", "secret"}
NATIVE_REVIEW_FIELDS = {"blog": frozenset({"comments_port_timeout_ms"})}
QUERY = """
SELECT 'native', module_slug, CAST(settings AS TEXT) FROM tenant_modules
UNION ALL
SELECT 'platform', category, CAST(settings AS TEXT) FROM platform_settings
"""


def declarations():
    packages = {}
    for path in sorted((ROOT / "crates/modules").glob("*/rustok-module.toml")):
        package = tomllib.loads(path.read_text())
        slug = package["module"]["slug"]
        if slug in packages:
            raise ValueError("Duplicate package identity")
        packages[slug] = package.get("settings", {})
    return packages


def platform_fields(category):
    fields = {}
    for name in PLATFORM[category].split():
        fields[name] = {}
        first, *rest = name.split("_")
        if rest and category in {"general", "features", "i18n", "oauth"}:
            fields[first + "".join(part.title() for part in rest)] = {}
    if category == "email":
        fields["smtp"] = {"properties": {key: {} for key in ("host", "port", "username")}}
    return fields


def field_paths(fields, prefix=""):
    for key, spec in fields.items():
        path = prefix + key
        yield path
        yield from nested_field_paths(spec, path)


def object_fields(spec):
    return spec.get("properties") or dict.fromkeys(spec.get("object_keys", ()), {})


def nested_field_paths(spec, path):
    yield from field_paths(object_fields(spec), path + ".")
    if (items := spec.get("items")) is not None:
        yield from nested_field_paths(items, path + "[]")


def inspect_fields(value, fields, counts, prefix="", review_fields=()):
    for key, item in value.items():
        if key not in fields:
            if key in review_fields:
                counts.setdefault("review_fields", Counter())[key] += 1
            else:
                counts["unknown_keys"] += 1
            continue
        path = prefix + key
        counts["fields"][path] += 1
        inspect_nested_fields(item, fields[key], counts, path)


def inspect_nested_fields(value, spec, counts, path):
    if properties := object_fields(spec):
        if isinstance(value, dict):
            inspect_fields(value, properties, counts, path + ".")
        else:
            counts["invalid_nested_shape"] += 1
    if (items := spec.get("items")) is not None:
        if isinstance(value, list):
            for child in value:
                inspect_nested_fields(child, items, counts, path + "[]")
        else:
            counts["invalid_nested_shape"] += 1


def secret_candidate(value):
    pending = [value]
    while pending:
        item = pending.pop()
        if isinstance(item, dict):
            if any(key in SECRET_KEYS and bool(child) for key, child in item.items()):
                return True
            pending.extend(item.values())
        elif isinstance(item, list):
            pending.extend(item)
    return False


def reject_json_constant(_value):
    raise ValueError("Settings require finite JSON numbers")


def summarize(rows, packages):
    schemas = {"native": packages, "platform": {key: platform_fields(key) for key in PLATFORM}}
    result = {kind: {} for kind in schemas}
    for kind, identity, raw in rows:
        known = identity in schemas[kind]
        counts = result[kind].setdefault(identity if known else "<unknown>", Counter())
        counts["rows"] += 1
        try:
            value = json.loads(raw, parse_constant=reject_json_constant)
        except (ValueError, TypeError, RecursionError):
            counts["invalid_json"] += 1
            continue
        if not isinstance(value, dict):
            counts["non_object"] += 1
            continue
        if not value:
            counts["empty"] += 1
        if secret_candidate(value):
            counts["secret_candidates"] += 1
        if known:
            counts.setdefault("fields", Counter())
            review_fields = NATIVE_REVIEW_FIELDS.get(identity, ()) if kind == "native" else ()
            inspect_fields(value, schemas[kind][identity], counts, review_fields=review_fields)
    return result


def read_sqlite(path):
    with closing(sqlite3.connect(path.resolve().as_uri() + "?mode=ro", uri=True)) as db:
        yield from db.execute(QUERY)


def read_postgres():
    # Use libpq configuration and a single statement snapshot. Suppress raw diagnostics.
    sql = "BEGIN READ ONLY; SELECT json_build_array(kind, name, doc) FROM (" + QUERY
    sql += ") AS inventory(kind, name, doc); ROLLBACK;"
    with subprocess.Popen(["psql", "-XAtq", "-w", "-v", "ON_ERROR_STOP=1", "-c", sql],
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as process:
        for line in process.stdout:
            yield json.loads(line)
        if process.wait():
            raise ValueError("PostgreSQL inventory failed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--sqlite", type=Path)
    source.add_argument("--postgres", action="store_true")
    args = parser.parse_args()
    packages = declarations()
    report = {"packages": len(packages), "declared": {
        slug: sorted(field_paths(fields)) for slug, fields in packages.items() if fields
    }}
    if args.sqlite or args.postgres:
        rows = read_sqlite(args.sqlite) if args.sqlite else read_postgres()
        try:
            report["stored"] = summarize(rows, packages)
        except (OSError, sqlite3.Error, ValueError, RecursionError):
            raise SystemExit("Settings inventory failed. Check the connection and schema.") from None
    print(json.dumps(report, sort_keys=True, indent=2))


if __name__ == "__main__":
    main()
