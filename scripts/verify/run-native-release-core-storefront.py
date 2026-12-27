#!/usr/bin/env python3
"""Run only the native release's exact Core + embedded Storefront contracts.

This is unsigned CI evidence from a disposable reviewed-shape composition.
It is not live candidate qualification, production signing or installation.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tomllib
import uuid

ROOT = Path(__file__).resolve().parents[2]
CASE_SOURCE = ROOT / "crates/modules/rustok-modules/src/native_release_test_evidence.rs"


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def fixture(work):
    original = (ROOT / "modules.browser-smoke.toml").read_text()
    initial = tomllib.loads(original)
    require(len(initial["modules"]) == 13 and all(
        spec.get("required") is True for spec in initial["modules"].values()
    ), "Expected the reviewed Core-only module snapshot")
    require(initial["settings"]["default_enabled"] == [], "Core fixture must not auto-enable optional owners")
    require(initial["build"]["server"] == {"embed_admin": False, "embed_storefront": False},
            "Unexpected browser smoke topology")
    # Preserve exactly the reviewed owner set and change only build target,
    # profile and native Storefront surface. A changed fixture fails closed.
    text = original
    for before, after in (
        ('target = "x86_64-pc-windows-msvc"', 'target = "x86_64-unknown-linux-gnu"'),
        ('profile = "dev"', 'profile = "release"'),
        ("embed_storefront = false", "embed_storefront = true"),
        ('stack = "next"', 'stack = "leptos"'),
    ):
        require(text.count(before) == 1, f"Core fixture shape changed: {before}")
        text = text.replace(before, after)
    manifest = work / "core-storefront.toml"
    manifest.write_text(text)
    selected = tomllib.loads(text)
    require(selected["modules"] == initial["modules"] and selected["settings"] == initial["settings"],
            "Core owners/settings changed")
    require(selected["build"]["server"] == {"embed_admin": False, "embed_storefront": True},
            "Only embedded Storefront must be selected")
    require(selected["build"]["storefront"][0]["stack"] == "leptos", "Storefront is not Leptos")
    return manifest


def exact_cases():
    # Use the same closed named case constants as the production Rust gate;
    # an unexpected declaration shape fails instead of selecting a wildcard.
    source = CASE_SOURCE.read_text()
    names = []
    for constant in ("CORE_CASES", "STOREFRONT_CASES"):
        pattern = rf"const {constant}: &\[&str\] = &\[\s*((?:\s*\"[A-Za-z0-9_:]+\"\s*,)+)\s*\];"
        found = re.findall(pattern, source)
        require(len(found) == 1, f"Native qualification case declaration changed: {constant}")
        names.extend(re.findall(r'"([A-Za-z0-9_:]+)"', found[0]))
    require(len(names) == len(set(names)) and names, "Missing or duplicate native cases")
    return sorted(names)


def run(args, env, capture=False):
    print("+", " ".join(map(str, args)), flush=True)
    result = subprocess.run(args, cwd=ROOT, env=env,
                            stdout=subprocess.PIPE if capture else None, text=True)
    if result.returncode and capture:
        print(result.stdout, flush=True)
    result.check_returncode()
    return result.stdout if capture else None


def verify_transcript(transcript, cases):
    require(len(transcript.encode()) <= 1024 * 1024, "Unbounded native transcript")
    lines = [line for line in transcript.splitlines() if line.strip()]
    require(len(lines) == len(cases) + 2, "Unexpected native test output")
    require(lines[0] == f"running {len(cases)} tests", "Wrong test count")
    require(sorted(lines[1:-1]) == [f"test {name} ... ok" for name in cases],
            "An exact native case did not pass")
    require(re.fullmatch(
        rf"test result: ok\. {len(cases)} passed; 0 failed; 0 ignored; 0 measured; \d+ filtered out; finished in \d+(?:\.\d+)?s", lines[-1]
    ), "Native libtest summary was not an exact success")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", required=True, type=Path)
    parser.add_argument("--fixture-only", action="store_true", help="Validate case set and manifest fixture without compiling")
    args = parser.parse_args()
    work = args.output_dir.resolve()
    work.mkdir(parents=True, exist_ok=False)
    manifest = fixture(work)
    cases = exact_cases()
    (work / "case-selection.json").write_text(json.dumps(cases, indent=2) + "\n")
    manifest_digest = sha(manifest)
    print(f"Selected {len(cases)} exact cases; manifest SHA-256 {manifest_digest}")
    if args.fixture_only:
        return
    lock_digest = sha(ROOT / "Cargo.lock")
    env = dict(os.environ, RUSTOK_MODULES_MANIFEST=str(manifest), SQLX_OFFLINE="true", CARGO_TERM_COLOR="never")
    selection = json.loads(run(
        ["cargo", "run", "--locked", "--quiet", "-p", "rustok-manifest",
         "--bin", "rustok-release-composition", "--", "installer",
         str(manifest), str(ROOT / "apps/server/Cargo.toml")], env, capture=True
    ))
    require(selection["target"] == "x86_64-unknown-linux-gnu" and selection["profile"] == "release",
            "Unexpected native plan")
    require(selection["embed_storefront"] and not selection["embed_admin"], "Unexpected surfaces")
    require(set(selection["modules"]) == set(tomllib.loads(manifest.read_text())["modules"])
            and selection["installer_cli_features"] == [], "Unexpected reviewed owner selection")
    features = selection["server_features"]
    require(features and all(re.fullmatch(r"[A-Za-z0-9_-]+", f) for f in features)
            and "embed-storefront" in features and "embed-admin" not in features and "default" not in features,
            "Invalid exact Cargo features")
    (work / "preparation-plan.json").write_text(json.dumps(selection, indent=2) + "\n")
    selected = ["--locked", "--release", "-p", "rustok-server", "--target", selection["target"],
                "--no-default-features", "--features", ",".join(features)]
    # Prime only this selected library's build/test graph. Run exactly the
    # production library case selection offline, not a workspace test suite.
    run(["cargo", "test", *selected, "--lib", "--no-run"], env)
    run(["cargo", "build", *selected, "--bin", "rustok-server"], env)
    target = Path(env.get("CARGO_TARGET_DIR", "target"))
    if not target.is_absolute():
        target = ROOT / target
    binary = target / selection["target"] / "release" / "rustok-server"
    binary_digest = sha(binary)
    nonce = str(uuid.uuid4())
    probe = subprocess.run([str(binary), "native-startup-probe", nonce], cwd=work, env={},
                           check=True, timeout=20, capture_output=True)
    require(len(probe.stdout) <= 4096, "Unbounded startup probe response")
    response = json.loads(probe.stdout)
    require(set(response) == {"nonce", "composition_revision", "composition_hash"}
            and response["nonce"] == nonce
            and re.fullmatch(r"rustok-distribution@[A-Za-z0-9_.+@-]+", response["composition_revision"])
            and re.fullmatch(r"[0-9a-f]{64}", response["composition_hash"]), "Wrong startup challenge")
    (work / "startup-probe.json").write_bytes(probe.stdout)
    transcript = run(["cargo", "test", *selected, "--offline", "--lib", "--",
                      "--exact", "--test-threads=1", *cases], env, capture=True)
    print(transcript)
    (work / "test-transcript.txt").write_text(transcript)
    verify_transcript(transcript, cases)
    require(sha(binary) == binary_digest, "Native executable changed during the tests")
    require(sha(manifest) == manifest_digest and sha(ROOT / "Cargo.lock") == lock_digest,
            "Reviewed manifest or lock changed during the test")
    evidence = {
        "scope": "unsigned Core/embedded-Storefront CI, not deployment admission",
        "cases": cases, "manifest_sha256": manifest_digest, "server_sha256": binary_digest,
        "lock_sha256": lock_digest, "transcript_sha256": sha(work / "test-transcript.txt"),
        "startup_probe": response,
    }
    (work / "unsigned-ci-evidence.json").write_text(json.dumps(evidence, indent=2) + "\n")
    print(json.dumps(evidence, indent=2))


if __name__ == "__main__":
    main()
