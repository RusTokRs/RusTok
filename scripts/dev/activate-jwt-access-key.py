#!/usr/bin/env python3
"""Activate a staged access JWT signer in one isolated local RusTok installation.

No tenant settings, migrations, cluster rollout or automatic rollback.
"""
from __future__ import annotations

import argparse
import contextlib
import fcntl
import http.client
import json
import os
import re
import stat
import subprocess
import tempfile
import time
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
MAX_DOCUMENT = 256 * 1024  # Auth's generation-document limit.
MAX_GENERATION = (1 << 63) - 1
# Maximum Auth access lifetime plus handoff/clock allowance. A shorter
# configured lifetime does not weaken this development command's policy.
OUTGOING_RETENTION = 30 * 24 * 60 * 60 + 120
MIN_STAGED_REMAINING = 120
ALGORITHMS = ("RS256", "ES256")
STATUS_FIELDS = "generation signer { kid algorithm verificationOnly { kid algorithm verifyUntil } }"
STATUS_QUERY = f"query {{ accessJwtSigningStatus {{ {STATUS_FIELDS} }} }}"
PREFLIGHT_QUERY = (
    "query($generation:String!,$kid:String!){"
    f"accessJwtSigningStatus{{{STATUS_FIELDS}}}"
    "isolatedAccessJwtPromotionReady(expectedGeneration:$generation,kid:$kid)}"
)


class ActivationError(Exception):
    """Invalid or unconfirmed activation. Messages must not contain secrets."""


class DurabilityUnconfirmed(ActivationError):
    """Replacement happened, but directory persistence could not be confirmed."""


def bounded_int(value, minimum, maximum):
    if not re.fullmatch(r"[0-9]{1,19}", value):
        raise argparse.ArgumentTypeError("expected a bounded decimal integer")
    result = int(value)
    if not minimum <= result <= maximum:
        raise argparse.ArgumentTypeError("integer outside allowed range")
    return result


def kid_value(value):
    if not re.fullmatch(r"[A-Za-z0-9_-]{1,64}", value):
        raise argparse.ArgumentTypeError("invalid key ID")
    return value


def private_parent(path):
    parent = path.parent.resolve(strict=True)
    metadata = parent.stat()
    if parent.is_relative_to(REPO_ROOT) or metadata.st_uid != os.getuid() or metadata.st_mode & 0o077:
        raise ActivationError("JWT files require a caller-owned private directory outside the checkout")
    return parent / path.name


def require_private_file(metadata):
    if (not stat.S_ISREG(metadata.st_mode) or metadata.st_uid != os.getuid()
            or metadata.st_mode & 0o077 or metadata.st_nlink != 1):
        raise ActivationError("Expected a caller-owned private regular file, not a link")


def read_private(path, limit):
    flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
    with os.fdopen(os.open(path, flags), "rb") as stream:
        require_private_file(os.fstat(stream.fileno()))
        data = stream.read(limit + 1)
    if not 0 < len(data) <= limit:
        raise ActivationError("JWT input size is outside the allowed bound")
    return data


@contextlib.contextmanager
def publication_lock(target):
    lock = target.with_name("." + target.name + ".activation.lock")
    fd = os.open(lock, os.O_CREAT | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_RDWR, 0o600)
    try:
        require_private_file(os.fstat(fd))
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise ActivationError("Another activation holds the file lock") from error
        yield
    finally:
        os.close(fd)


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ActivationError("Duplicate JSON member")
        result[key] = value
    return result


def json_document(data):
    return json.loads(data, object_pairs_hook=unique_object)


def signer(entry):
    algorithm = entry.get("algorithm", "RS256")
    public_field = "public_key_pem" if "algorithm" in entry else "rsa_public_key_pem"
    return entry["keyring"]["active_kid"], algorithm, entry[public_field].strip()


def history(entry):
    return {
        key["kid"]: (key.get("algorithm", "RS256"), key["material"].strip(), key["verify_until"])
        for key in entry["keyring"].get("verification_keys", [])
    }


def plan(active, candidate, expected_generation, selected_kid, now):
    """Deployment policy only; Rust validates both complete key documents."""
    if active["generation"] != expected_generation or candidate["generation"] != expected_generation + 1:
        raise ActivationError("The candidate must immediately follow the expected current generation")
    for purpose in ("password_reset", "email_verification", "invite"):
        if active[purpose] != candidate[purpose]:
            raise ActivationError("An access promotion cannot change any internal-link ring")
    current = active["access"]
    proposed = candidate["access"]
    old_kid, old_algorithm, old_public = signer(current)
    new_kid, new_algorithm, new_public = signer(proposed)
    if new_kid != selected_kid or new_kid == old_kid:
        raise ActivationError("The selected staged key must be the proposed new signer")

    before = history(current)
    after = history(proposed)
    staged = before.get(new_kid)
    if staged is None or staged[:2] != (new_algorithm, new_public) or staged[2] <= now + MIN_STAGED_REMAINING:
        raise ActivationError("The exact candidate must already be staged with adequate verification time")
    retired = after.get(old_kid)
    if retired is None or retired[:2] != (old_algorithm, old_public) or retired[2] <= now + OUTGOING_RETENTION:
        raise ActivationError("Retain the exact old access verifier for over 30 days plus two minutes")
    if set(after) != (set(before) - {new_kid}) | {old_kid} or any(
        after[kid] != before[kid] for kid in before if kid != new_kid
    ):
        raise ActivationError("The candidate must preserve all other verification history")
    return (old_kid, old_algorithm, new_kid, new_algorithm, staged[2])


def validate_document(binary, path):
    env = dict(os.environ, RUSTOK_JWT_KEYRING_FILE=str(path))
    try:
        subprocess.run(
            [str(binary), "validate-jwt-keyring"], env=env, timeout=30, check=True,
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
    except (OSError, subprocess.SubprocessError) as error:
        raise ActivationError("The server's JWT document validator did not approve the file") from error


def fetch_status(port, token, timeout, generation=None, kid=None):
    """Send only to the explicitly selected loopback port, without redirects or proxies."""
    body = {"query": STATUS_QUERY} if generation is None else {
        "query": PREFLIGHT_QUERY, "variables": {"generation": str(generation), "kid": kid},
    }
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)
    try:
        conn.request("POST", "/api/graphql", body=json.dumps(body).encode("utf-8"), headers={
            "Content-Type": "application/json", "Accept": "application/json",
            "X-Rustok-Host-Token": token, "Cache-Control": "no-store",
        })
        response = conn.getresponse()
        if response.status != 200:
            return None
        payload = response.read(16 * 1024 + 1)
        if len(payload) > 16 * 1024:
            return None
        result = json_document(payload)
        if not isinstance(result, dict) or result.get("errors") or not isinstance(result.get("data"), dict):
            return None
        return result["data"]
    except (OSError, http.client.HTTPException, ValueError, RecursionError, ActivationError):
        return None
    finally:
        conn.close()


def observed_signer(response, generation, kid, algorithm):
    if not response:
        return None
    status = response.get("accessJwtSigningStatus")
    if not isinstance(status, dict) or status.get("generation") != str(generation):
        return None
    current = status.get("signer")
    if not isinstance(current, dict) or current.get("kid") != kid or current.get("algorithm") != algorithm:
        return None
    return current


def confirmed_staging(response, generation, change):
    old_kid, old_algorithm, kid, algorithm, cutoff = change
    current = observed_signer(response, generation, old_kid, old_algorithm)
    if current is None or response.get("isolatedAccessJwtPromotionReady") is not True:
        return False
    verifiers = current.get("verificationOnly")
    return isinstance(verifiers, list) and {
        "kid": kid, "algorithm": algorithm, "verifyUntil": str(cutoff),
    } in verifiers


def observe(port, token, generation, kid, algorithm, wait):
    deadline = time.monotonic() + wait
    while (remaining := deadline - time.monotonic()) > 0:
        data = fetch_status(port, token, min(2, remaining))
        if observed_signer(data, generation, kid, algorithm) is not None:
            return time.monotonic() <= deadline
        status = data.get("accessJwtSigningStatus") if data else None
        reported = status.get("generation") if isinstance(status, dict) else None
        if isinstance(reported, str) and re.fullmatch(r"[0-9]{1,19}", reported) and int(reported) > generation:
            return False
        time.sleep(min(0.5, max(0, deadline - time.monotonic())))
    return False


def activate(args, token):
    target = private_parent(args.active)
    candidate = private_parent(args.candidate)
    if candidate == target:
        raise ActivationError("The candidate must be a separate prepared file")
    validator = args.server_bin.resolve(strict=True)
    with publication_lock(target):
        previous = read_private(target, MAX_DOCUMENT)
        proposed = read_private(candidate, MAX_DOCUMENT)
        fd, scratch_name = tempfile.mkstemp(dir=target.parent, prefix=".jwt-activation-")
        scratch = Path(scratch_name)
        try:
            with os.fdopen(fd, "wb") as stream:
                os.fchmod(stream.fileno(), 0o600)
                stream.write(proposed)
                stream.flush()
                os.fsync(stream.fileno())
            validate_document(validator, target)
            validate_document(validator, scratch)
            active, next_config = json_document(previous), json_document(proposed)
            change = plan(active, next_config, args.expected_generation, args.kid, int(time.time()))
            preflight = fetch_status(args.port, token, 3, args.expected_generation, args.kid)
            if not confirmed_staging(preflight, args.expected_generation, change):
                raise ActivationError("The server did not confirm the exact current signer and unused staged key")
            if read_private(target, MAX_DOCUMENT) != previous:
                raise ActivationError("The active document changed during preflight")
            plan(active, next_config, args.expected_generation, args.kid, int(time.time()))
            # Directory mounted into the host; only cooperating publishers
            # may write this isolated deployment source.
            directory = os.open(target.parent, os.O_RDONLY | os.O_DIRECTORY)
            try:
                os.replace(scratch, target)
                try:
                    os.fsync(directory)
                except OSError as error:
                    raise DurabilityUnconfirmed("File replaced; directory persistence is unconfirmed") from error
            finally:
                os.close(directory)
        finally:
            scratch.unlink(missing_ok=True)
        algorithm = change[3]
        return observe(args.port, token, args.expected_generation + 1, args.kid, algorithm, args.wait), algorithm


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    common = argparse.ArgumentParser(add_help=False)
    common.add_argument("--port", required=True, type=lambda s: bounded_int(s, 1, 65535))
    common.add_argument("--host-token-file", type=Path, required=True)
    common.add_argument("--kid", type=kid_value, required=True)
    common.add_argument("--wait", type=lambda s: bounded_int(s, 1, 60), default=20)
    commands = parser.add_subparsers(dest="command", required=True)
    apply = commands.add_parser("activate", parents=[common])
    apply.add_argument("--active", type=Path, required=True)
    apply.add_argument("--candidate", type=Path, required=True)
    apply.add_argument("--server-bin", type=Path, required=True)
    apply.add_argument("--expected-generation", type=lambda s: bounded_int(s, 1, MAX_GENERATION - 1), required=True)
    apply.add_argument("--confirm", action="store_true", required=True, help="write the validated next generation")
    verify = commands.add_parser("observe", parents=[common])
    verify.add_argument("--generation", type=lambda s: bounded_int(s, 1, MAX_GENERATION), required=True)
    verify.add_argument("--algorithm", choices=ALGORITHMS, required=True)
    args = parser.parse_args()
    try:
        token = read_private(private_parent(args.host_token_file), 1024).decode("ascii").strip()
        if not re.fullmatch(r"[!-~]{1,1024}", token):
            raise ActivationError("Invalid host-read credential file")
        if args.command == "activate":
            applied, algorithm = activate(args, token)
            generation = args.expected_generation + 1
            pending = "document_published_activation_unconfirmed"
        else:
            generation = args.generation
            algorithm = args.algorithm
            applied = observe(args.port, token, generation, args.kid, args.algorithm, args.wait)
            pending = "activation_unconfirmed"
    except DurabilityUnconfirmed:
        print(json.dumps({"status": "document_durability_unconfirmed"}))
        return 2
    except ActivationError as error:
        parser.exit(1, f"JWT activation refused: {error}\n")
    except KeyboardInterrupt:
        print(json.dumps({"status": "interrupted_check_current_generation"}))
        return 2
    except (OSError, ValueError, KeyError, TypeError, RecursionError, subprocess.SubprocessError):
        parser.exit(1, "JWT command could not complete; inspect the current generation before retrying\n")
    print(json.dumps({"status": "locally_active" if applied else pending, "generation": str(generation), "kid": args.kid, "algorithm": algorithm}))
    return 0 if applied else 2


if __name__ == "__main__":
    raise SystemExit(main())
