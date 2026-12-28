"""Local test-only supervisor for the durable platform-built publication fixture.

Runs actual pinned Cargo, Rust, Clippy, tests, Wasmtime scenario and RustSec
audit; the deployed OCI sandbox/mount/containment contract is NOT exercised.
The caller must provide a separately verified local SDK package candidate.
"""
import hashlib
import json
import os
from pathlib import Path
import re
import resource
import shutil
import subprocess
import sys
import time
import tomllib

BUILDER = "https://fixture.rustok.invalid/local-build-supervisor"
SOURCE = "https://fixture.rustok.invalid/reviewed-source"
SOURCE_REF = "owner-receipted"
BUILD_TYPE = "https://fixture.rustok.invalid/wasm-component"
EXTERNAL_BUILDER = "https://fixture.rustok.invalid/external-author"
EXTERNAL_SOURCE = "https://fixture.rustok.invalid/external-source"
EXTERNAL_REF = "externally-built"
EXTERNAL_BUILD_TYPE = "https://fixture.rustok.invalid/external-wasm"
LICENCES = ["MIT", "Apache-2.0", "BUSL-1.1"]
CACHE_DIRECTORY = "index.crates.io-1949cf8c6b5b557f"


def digest(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def compact(value):
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False).encode()


def protocol_digest(domain, *values):
    return digest(b"\0".join([domain.encode(), *(value.encode() for value in values)]))


def request_digest(domain, raw):
    return digest(domain.encode() + b"\0" + len(raw).to_bytes(8, "big") + raw)


def read_packages(lock):
    return tomllib.loads(lock.decode())["package"]


def prepare(args, root, test_binary, repo):
    """Prepare source and lock before starting provider credentials or jobs."""
    sdk_output = root / "sdk-unpacked"
    revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, text=True).strip()
    evidence = subprocess.check_output([
        sys.executable, str(repo / "scripts/verify/verify-module-sdk-package.py"),
        "--archive", str(args.sdk_package), "--output", str(sdk_output),
        "--revision", revision,
    ], cwd=repo)
    sdk = json.loads(evidence)
    candidate = sdk_output / ("rustok-module-sdk-" + sdk["version"])
    assert sdk["archive_sha256"] == digest(args.sdk_package.read_bytes()).removeprefix("sha256:")
    # Generate the candidate's genuine resolved closure via a local patch
    # solely during fixture preparation. The actual submitted archive has no
    # patch/path dependency and carries the independently checked package hash.
    cargo_env = {**os.environ, "RUSTC": str(args.rustc)}
    patch = f'patch.crates-io.rustok-module-sdk.path={json.dumps(str(candidate))}'
    # The provider is deliberately local: it supplies exact checksum-verified
    # archives only, including the unpublished SDK candidate, never a fabricated
    # claim that crates.io published it. The worker independently validates all
    # archive contents and reconstructs the cold sparse index/seed.
    provider = root / "fixture-provider"
    cache = provider / "registry/cache" / CACHE_DIRECTORY
    cache.mkdir(parents=True, exist_ok=True)
    cargo_home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    lock_digests = {}
    for version in ("1.0.0", "2.0.0"):
        source = root / f"platform-source-{version}"
        subprocess.run([str(test_binary), "--ignored", "--exact", "prepare_platform_source"],
                       env={**os.environ, "RUSTOK_PLATFORM_FIXTURE_SOURCE": str(source), "RUSTOK_PLATFORM_FIXTURE_VERSION": version}, check=True)
        # The fixture author explicitly licenses its own source. The SDK candidate
        # and every locked dependency retain their actual package licenses.
        manifest = source / "Cargo.toml"
        contents = manifest.read_text()
        assert contents.count("publish = false\n") == 1
        manifest.write_text(contents.replace("publish = false\n", 'publish = false\nlicense = "MIT"\n'))
        for command in (["generate-lockfile"], ["fetch", "--locked"]):
            subprocess.run([str(args.cargo), "--config", patch, *command],
                           cwd=source, env=cargo_env, check=True)
        if args.external_publication:
            # External author builds before any platform request, using the actual
            # verified SDK candidate patch and exact generated lock; unlike the
            # platform cold-cache fixture, this does not rewrite the candidate lock.
            prepare_external_component(args, root, source, version, patch, cargo_env, test_binary)
            continue
        lock_path = source / "Cargo.lock"
        original_lock = lock_path.read_text()
        sections = original_lock.split("[[package]]")
        matching = [i for i, section in enumerate(sections) if section.startswith('\nname = "rustok-module-sdk"\n')]
        assert len(matching) == 1
        index = matching[0]
        assert "source =" not in sections[index] and "checksum =" not in sections[index]
        version_line = 'version = ' + json.dumps(sdk["version"]) + '\n'
        assert sections[index].count(version_line) == 1
        sections[index] = sections[index].replace(
            version_line, version_line + 'source = "registry+https://github.com/rust-lang/crates.io-index"\n'
            + 'checksum = ' + json.dumps(sdk["archive_sha256"]) + '\n', 1)
        lock_path.write_text("[[package]]".join(sections))
        for package in read_packages(lock_path.read_bytes()):
            if "source" not in package:
                continue
            assert package["source"] == "registry+https://github.com/rust-lang/crates.io-index"
            filename = f'{package["name"]}-{package["version"]}.crate'
            if package["name"] == "rustok-module-sdk":
                archive = args.sdk_package
            else:
                candidates = [p for p in (cargo_home / "registry/cache").glob("*/" + filename)
                              if p.is_file() and digest(p.read_bytes()) == "sha256:" + package["checksum"]]
                assert candidates, f"missing checksum-verified fixture archive {filename}"
                archive = candidates[0]
            assert digest(archive.read_bytes()) == "sha256:" + package["checksum"]
            shutil.copyfile(archive, cache / filename)
        lock_digests[version] = digest(lock_path.read_bytes())
    if args.external_publication:
        return None
    advisory_revision = subprocess.check_output(["git", "-C", str(args.advisory_db), "rev-parse", "HEAD"], text=True).strip()
    config = {
        "root": str(root), "provider": str(provider), "test": str(test_binary),
        "audit": str(args.cargo_audit), "audit_db": str(args.advisory_db),
        "advisory_revision": advisory_revision,
        "lock_digests": lock_digests,
        "sdk_archive": sdk["archive_sha256"],
    }
    # Generate a self-contained exact launcher/materializer executable. The
    # worker pins the whole program, not an unpinned imported script.
    body = Path(__file__).read_text()
    for name, function in (("platform-launcher", "launch"), ("platform-materializer", "materialize")):
        path = root / name
        path.write_text(f"#!{sys.executable}\n{body}\n{function}({config!r})\n")
        path.chmod(0o700)
    for name in ("source-cas", "build-work", "build-cargo"):
        (root / name).mkdir()
    image = digest(b"local platform publication fixture: NOT an OCI deployment")
    attestation = {
        "protocol_version": 2, "runtime": "gvisor", "image_digest": image,
        "launcher_digest": digest((root / "platform-launcher").read_bytes()),
        "privileged": False, "host_mounts": False, "container_socket": False,
        "host_pid": False, "host_network": False, "tenant_database_access": False,
        "general_platform_secret_access": False, "network_mode": "none",
        "resource_limits": True, "pid_limit": 64, "file_limit": 4096,
        "ephemeral_job": True, "read_only_cargo_seed": True,
        "private_writable_cargo_home": True, "private_supervisor_receipt": True,
    }
    # This attestation is exclusively a test input to the real worker protocol.
    # Do not reuse it as evidence of runtime isolation.
    (root / "platform-local-attestation.json").write_bytes(compact(attestation))
    return image


def prepare_external_component(args, root, source, version, patch, cargo_env, test_binary):
    output = root / f"external-output-{version}"
    output.mkdir()
    target_dir = root / f"external-compile-target-{version}"
    cargo_env = {**cargo_env, "CARGO_TARGET_DIR": str(target_dir), "CARGO_BUILD_JOBS": "2"}
    lock = source / "Cargo.lock"
    target = "wasm32-wasip2"
    def cargo(command, *flags, capture=False):
        return subprocess.run([str(args.cargo), command, "--config", patch, *flags],
            cwd=source, env=cargo_env, stdout=subprocess.PIPE if capture else None, check=True).stdout
    subprocess.run([str(args.cargo), "fmt", "--all", "--", "--check"], cwd=source, env=cargo_env, check=True)
    cargo("check", "--locked", "--offline", "--target", target)
    cargo("clippy", "--locked", "--offline", "--target", target, "--lib", "--", "-D", "warnings")
    cargo("test", "--locked", "--offline", "--test", "contract")
    cargo("build", "--locked", "--offline", "--release", "--target", target)
    component_path = target_dir / target / "release" / "owner_platform_module.wasm"
    shutil.copyfile(component_path, output / "component.wasm")
    wit = subprocess.check_output([str(args.wasm_tools), "component", "wit", str(output / "component.wasm")])
    assert b"import rustok:module/host@1.0.0" in wit and b"export run:" in wit
    subprocess.run([str(test_binary), "--ignored", "--exact", "execute_platform_scenario"],
                   env={**os.environ, "RUSTOK_MODULE_BUILD_SOURCE_DIR": str(source),
                       "RUSTOK_MODULE_BUILD_OUTPUT_DIR": str(output)}, check=True)
    metadata = json.loads(cargo("metadata", "--locked", "--offline", "--format-version", "1", capture=True))
    audit = json.loads(subprocess.check_output([str(args.cargo_audit), "audit", "--db", str(args.advisory_db),
        "--no-fetch", "--no-yanked", "--deny", "warnings", "--file", str(lock), "--json"], cwd=source))
    assert audit["vulnerabilities"]["count"] == 0 and not audit["vulnerabilities"]["found"]
    def component(row):
        return {"type": "library", "name": row["name"], "version": row["version"], "licenses": licenses(row["license"])}
    root_package = next(row for row in metadata["packages"] if row["name"] == "owner-platform-module")
    bom = {"bomFormat":"CycloneDX","specVersion":"1.6","version":1,
           "metadata":{"component":component(root_package)},
           "components":[component(row) for row in metadata["packages"] if row["id"] != root_package["id"]],
           "vulnerabilities":[]}
    (output / "sbom.cdx.json").write_bytes(compact(bom))
    (output / "external-build-evidence.json").write_bytes(compact({
        "lock_digest": digest(lock.read_bytes()), "component_digest": digest((output / "component.wasm").read_bytes()),
        "sdk_candidate_sha256": digest(args.sdk_package.read_bytes()),
        "advisory_revision": subprocess.check_output(["git","-C",str(args.advisory_db),"rev-parse","HEAD"],text=True).strip(),
        "audit": audit,
    }))


def build_environment(args, root, registry, repository, key, port, image):
    return {
        "RUSTOK_PLATFORM_BUILD_WORKER": str(args.build_worker),
        "RUSTOK_PLATFORM_BUILD_ENDPOINT": f"https://127.0.0.1:{port}",
        "RUSTOK_PLATFORM_BUILD_CLIENT_CLIENT_CERT_PEM": str(root / "allowed.pem"),
        "RUSTOK_PLATFORM_BUILD_CLIENT_CLIENT_KEY_PEM": str(root / "allowed.key"),
        "RUSTOK_PLATFORM_BUILD_CLIENT_SERVER_CA_PEM": str(root / "ca.pem"),
        "RUSTOK_PLATFORM_BUILD_CLIENT_SERVER_DOMAIN": "localhost",
        "RUSTOK_MODULE_BUILD_LISTEN_ADDR": f"127.0.0.1:{port}",
        "RUSTOK_MODULE_BUILD_SERVER_CERT_PEM": str(root / "worker.pem"),
        "RUSTOK_MODULE_BUILD_SERVER_KEY_PEM": str(root / "worker.key"),
        "RUSTOK_MODULE_BUILD_CLIENT_CA_PEM": str(root / "ca.pem"),
        "RUSTOK_MODULE_BUILD_REQUEST_TIMEOUT_MS": "300000",
        "RUSTOK_MODULE_BUILD_CONCURRENCY_LIMIT": "1",
        "RUSTOK_MODULE_BUILD_MAX_MESSAGE_SIZE": "1048576",
        "RUSTOK_MODULE_BUILD_JOB_RUNTIME": "gvisor",
        "RUSTOK_MODULE_BUILD_JOB_IMAGE_DIGEST": image,
        "RUSTOK_MODULE_BUILD_JOB_LAUNCHER": str(root / "platform-launcher"),
        "RUSTOK_MODULE_BUILD_JOB_LAUNCHER_DIGEST": digest((root / "platform-launcher").read_bytes()),
        "RUSTOK_MODULE_BUILD_ISOLATION_ATTESTATION": str(root / "platform-local-attestation.json"),
        "RUSTOK_MODULE_BUILD_WORKDIR": str(root / "build-work"),
        "RUSTOK_MODULE_BUILD_SOURCE_ROOT": str(root / "source-cas"),
        "RUSTOK_MODULE_BUILD_CARGO": str(args.cargo),
        "RUSTOK_MODULE_BUILD_CARGO_DIGEST": digest(args.cargo.read_bytes()),
        "RUSTOK_MODULE_BUILD_RUSTC": str(args.rustc),
        "RUSTOK_MODULE_BUILD_RUSTC_DIGEST": digest(args.rustc.read_bytes()),
        "RUSTOK_MODULE_BUILD_CARGO_HOME": str(root / "build-cargo"),
        "RUSTOK_MODULE_BUILD_WASM_TOOLS": str(args.wasm_tools),
        "RUSTOK_MODULE_BUILD_WASM_TOOLS_DIGEST": digest(args.wasm_tools.read_bytes()),
        "RUSTOK_MODULE_BUILD_DEPENDENCY_MATERIALIZER": str(root / "platform-materializer"),
        "RUSTOK_MODULE_BUILD_DEPENDENCY_MATERIALIZER_DIGEST": digest((root / "platform-materializer").read_bytes()),
        "RUSTOK_MODULE_BUILD_PUBLICATION_REGISTRY": registry,
        "RUSTOK_MODULE_BUILD_PUBLICATION_REPOSITORY": repository,
        "RUSTOK_MODULE_BUILD_COSIGN_PROGRAM": str(args.cosign),
        "RUSTOK_MODULE_BUILD_COSIGN_PROGRAM_DIGEST": digest(args.cosign.read_bytes()),
        "RUSTOK_MODULE_BUILD_COSIGN_KEY_REFERENCE": f"hashivault://{key}",
        "RUSTOK_MODULE_BUILD_COSIGN_SIGNING_MODE": "private_key_only",
        "RUSTOK_MODULE_BUILD_REGISTRY_CREDENTIAL_BROKER": str(root / "broker"),
        "RUSTOK_MODULE_BUILD_REGISTRY_CREDENTIAL_BROKER_DIGEST": digest((root / "broker").read_bytes()),
    }


def materialize(config):
    env = os.environ
    raw = sys.stdin.buffer.read()
    request = json.loads(raw)
    assert env["RUSTOK_MODULE_DEPENDENCY_MATERIALIZER_PROTOCOL_VERSION"] == "3"
    request_identity = request_digest("rustok.module.build.materializer-request.v1", raw)
    assert request_identity == env["RUSTOK_MODULE_DEPENDENCY_MATERIALIZER_REQUEST_DIGEST"]
    source = Path(env["RUSTOK_MODULE_DEPENDENCY_MATERIALIZER_SOURCE_DIR"])
    lock_digest = digest((source / "Cargo.lock").read_bytes())
    assert lock_digest in config["lock_digests"].values() and lock_digest == request["dependency_policy"]["lock_digest"]
    home = Path(env["RUSTOK_MODULE_DEPENDENCY_MATERIALIZER_CARGO_HOME"])
    assert not list(home.iterdir())
    shutil.copytree(Path(config["provider"]) / "registry", home / "registry")
    endpoints = json.loads(env["RUSTOK_MODULE_DEPENDENCY_MATERIALIZER_ENDPOINTS_JSON"])
    assert endpoints == request["network_policy"]["scoped_dependency_materialization"]["endpoints"]
    sys.stdout.buffer.write(compact({
        "protocol_version": 3, "request_digest": request_identity,
        "execution_fence_digest": env["RUSTOK_MODULE_DEPENDENCY_MATERIALIZER_EXECUTION_FENCE_DIGEST"],
        "request_id": request["request_id"], "attempt": request["attempt"],
        "source_digest": request["source"]["digest"], "dependency_lock_digest": lock_digest,
        "endpoints": endpoints, "outcome": "materialized",
    }))


def licenses(expression):
    # The finite set of actual fixture package licenses is checked
    # conservatively; every alternative must be allowed by the verifier.
    identifiers = re.split(r"\s+(?:OR|AND)\s+", expression)
    assert identifiers and all(identifier in LICENCES for identifier in identifiers), expression
    return [{"license": {"id": identifier}} for identifier in identifiers]


def launch(config):
    env = os.environ
    started = time.monotonic()
    raw = sys.stdin.buffer.read()
    request = json.loads(raw)
    identity = request_digest("rustok.module.build.oci-job-request.v1", raw)
    assert identity == env["RUSTOK_MODULE_BUILD_REQUEST_DIGEST"]
    assert env["RUSTOK_MODULE_BUILD_OCI_JOB_RECEIPT_PROTOCOL_VERSION"] == "8"
    root = Path(config["root"])
    with (root / "platform-launch.calls").open("a") as calls:
        calls.write(request["request_id"] + "\n")
    source, output = (Path(env[key]) for key in ("RUSTOK_MODULE_BUILD_SOURCE_DIR", "RUSTOK_MODULE_BUILD_OUTPUT_DIR"))
    lock = source / "Cargo.lock"
    lock_digest = digest(lock.read_bytes())
    assert lock_digest == config["lock_digests"][request["expected_version"]] == request["dependency_policy"]["lock_digest"]
    seed, home = Path(env["RUSTOK_MODULE_BUILD_CARGO_CACHE_SEED"]), Path(env["CARGO_HOME"])
    assert seed != home and not list(home.iterdir())
    shutil.copytree(seed, home, dirs_exist_ok=True)
    cargo = Path(env["RUSTOK_MODULE_BUILD_CARGO"])
    rustc = Path(env["RUSTC"])
    assert digest(cargo.read_bytes()) == env["RUSTOK_MODULE_BUILD_CARGO_DIGEST"]
    assert digest(rustc.read_bytes()) == env["RUSTOK_MODULE_BUILD_RUSTC_DIGEST"]
    # Pass only the local guest's required paths, not the supervisor receipt
    # path or any provider environment. This is environment separation, not
    # a physical filesystem/network isolation proof.
    for key in ("VAULT_TOKEN", "DOCKER_CONFIG", "AWS_ACCESS_KEY_ID", "DATABASE_URL"):
        assert key not in env
    run_env = {key: env[key] for key in ("HOME", "CARGO_HOME", "CARGO_TARGET_DIR", "CARGO_TERM_COLOR",
        "RUSTC", "RUSTUP_TOOLCHAIN", "RUSTOK_MODULE_BUILD_SOURCE_DIR", "RUSTOK_MODULE_BUILD_OUTPUT_DIR")}
    run_env.update({"PATH": str(cargo.parent) + ":/usr/bin:/bin", "CARGO_NET_OFFLINE": "true",
        "CARGO_BUILD_JOBS": str(request["limits"]["cpu_cores"])})
    target = request["toolchain"]["component_target"]
    assert target == "wasm32-wasip2"
    profiles = request["validation_profiles"]
    assert profiles == ["format", "check", "lint", "test", "dependency_policy", "vulnerability"]
    log_path = root / ("launcher-" + request["request_id"] + ".log")

    def run(argv, capture=False):
        with log_path.open("ab") as log:
            log.write((repr([str(x) for x in argv]) + "\n").encode())
            result = subprocess.run([str(x) for x in argv], cwd=source, env=run_env,
                                    stdout=subprocess.PIPE if capture else log, stderr=log, check=True)
            return result.stdout

    def cargo_run(*argv, capture=False):
        return run([cargo, *argv], capture=capture)

    cargo_run("fmt", "--all", "--", "--check")
    cargo_run("check", "--locked", "--offline", "--target", target)
    cargo_run("clippy", "--locked", "--offline", "--target", target, "--lib", "--", "-D", "warnings")
    cargo_run("test", "--locked", "--offline", "--test", "contract")
    cargo_run("build", "--locked", "--offline", "--release", "--target", target)
    shutil.copyfile(Path(env["CARGO_TARGET_DIR"]) / target / "release" /
                    (request["expected_module_slug"].replace("-", "_") + ".wasm"), output / "component.wasm")
    run([config["test"], "--ignored", "--exact", "execute_platform_scenario", "--nocapture"])
    comparison_path = output / "fixture-scenario-comparison.json"
    comparison = json.loads(comparison_path.read_bytes())
    comparison_path.unlink()
    assert comparison["scenario_digest"] == request["scenario"]["digest"] and comparison["result"] == "success"
    # Metadata traverses the same actual checksum-pinned closure. The worker
    # already ran the separate strict dependency-policy admission and cold
    # cache reconstruction; repeat metadata here from the copied seed.
    metadata = json.loads(cargo_run("metadata", "--locked", "--offline", "--format-version", "1", capture=True))
    packages = read_packages(lock.read_bytes())
    rows = {row["name"]: row for row in metadata["packages"]}
    assert {(p["name"], p["version"]) for p in packages} == {(row["name"], row["version"]) for row in rows.values()}
    audit = json.loads(run([config["audit"], "audit", "--db", config["audit_db"], "--no-fetch",
                            "--no-yanked", "--deny", "warnings", "--file", lock, "--json"], capture=True))
    assert audit["vulnerabilities"]["count"] == 0 and not audit["vulnerabilities"]["found"], audit
    (root / ("policy-" + request["request_id"] + ".json")).write_bytes(compact({
        "lock_digest": lock_digest, "sdk_candidate_sha256": config["sdk_archive"],
        "advisory_revision": config["advisory_revision"], "audit": audit,
        "packages": [{"name": row["name"], "version": row["version"], "license": row["license"]}
                     for row in metadata["packages"]],
    }))
    # The local derived cache deliberately cannot assert crates.io yanking.
    # The real advisory scan above is bound to the exact lock and snapshot.
    def component(row):
        return {"type": "library", "name": row["name"], "version": row["version"], "licenses": licenses(row["license"])}
    root_package = next(row for row in metadata["packages"] if row["source"] is None)
    bom = {"bomFormat": "CycloneDX", "specVersion": "1.6", "version": 1,
           "metadata": {"component": component(root_package),
                        "properties": [{"name": "fixture:rustsec-advisory-revision", "value": config["advisory_revision"]},
                                       {"name": "fixture:sdk-candidate-sha256", "value": config["sdk_archive"]}]},
           "components": [component(row) for row in metadata["packages"] if row["source"] is not None],
           "vulnerabilities": []}
    validation = [{"profile": profile, "outcome": "passed"} for profile in profiles]
    payload_digest = digest((output / "component.wasm").read_bytes())
    toolchain = protocol_digest("rustok.module.build.toolchain.v1", request["toolchain"]["rust_toolchain"], target)
    wit = protocol_digest("rustok.module.build.wit.v1", request["wit"]["world"], request["wit"]["version"])
    rustok = {
        "sourceDigest": request["source"]["digest"], "dependencyLockDigest": lock_digest,
        "toolchainDigest": toolchain, "witDigest": wit, "scenarioDigest": comparison["scenario_digest"],
        "scenarioResult": comparison["result"], "sdkVersion": request["authoring"]["sdk_version"],
        "templateVersion": request["authoring"]["template_version"], "expectedModuleSlug": request["expected_module_slug"],
        "expectedVersion": request["expected_version"], "runtimeAbi": request["runtime_abi"], "attempt": request["attempt"],
        "validationProfiles": profiles, "validationResults": validation,
    }
    provenance = {
        "_type": "https://in-toto.io/Statement/v1", "subject": [{"name": "component.wasm", "digest": {"sha256": payload_digest.removeprefix("sha256:")}}],
        "predicateType": "https://slsa.dev/provenance/v1",
        "predicate": {"buildDefinition": {"buildType": BUILD_TYPE,
            "externalParameters": {"source": {"uri": SOURCE, "ref": SOURCE_REF}, "rustok": rustok}},
            "runDetails": {"builder": {"id": BUILDER}}},
    }
    sbom_bytes, provenance_bytes = compact(bom), compact(provenance)
    (output / "sbom.cdx.json").write_bytes(sbom_bytes)
    (output / "provenance.intoto.json").write_bytes(provenance_bytes)
    result = {
        "protocol_version": request["protocol_version"], "request_id": request["request_id"],
        "tenant_id": request["context"]["tenant_id"], "attempt": request["attempt"], "outcome": "succeeded",
        "source_digest": request["source"]["digest"], "dependency_lock_digest": lock_digest,
        "toolchain_digest": toolchain, "wit_digest": wit, "component_digest": payload_digest,
        "sbom_digest": digest(sbom_bytes), "provenance_digest": digest(provenance_bytes),
        "component_interface": {"exports": ["run"], "imports": ["rustok:module/host@1.0.0"]},
        "evidence": {"log_reference": f'fixture://build/{request["request_id"]}/log',
                     "policy_report_reference": f'fixture://build/{request["request_id"]}/policy',
                     "validation_results": validation, "scenario_comparison": comparison, "diagnostics": []},
        "publication": None, "metrics": {"duration_ms": int((time.monotonic()-started)*1000),
                    "peak_memory_bytes": resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss * 1024,
                    "output_bytes": sum(path.stat().st_size for path in output.iterdir() if path.is_file())},
        "retryable": False, "next_action": "admit_artifact",
    }
    raw_result = compact(result)
    receipt = {
        "protocol_version": 8, "request_id": request["request_id"], "source_digest": request["source"]["digest"],
        "scenario_digest": comparison["scenario_digest"], "attempt": request["attempt"], "dependency_lock_digest": lock_digest,
        "toolchain_digest": toolchain, "wit_digest": wit, "component_target": target, "cargo_digest": env["RUSTOK_MODULE_BUILD_CARGO_DIGEST"],
        "rustc_digest": env["RUSTOK_MODULE_BUILD_RUSTC_DIGEST"], "request_digest": identity,
        "execution_fence_digest": env["RUSTOK_MODULE_BUILD_EXECUTION_FENCE_DIGEST"],
        "cargo_cache_digest": env["RUSTOK_MODULE_BUILD_CARGO_CACHE_DIGEST"],
        "result_digest": digest(b"rustok.module.build.oci-result.v1\0" + raw_result),
        "runtime": env["RUSTOK_MODULE_BUILD_OCI_RUNTIME"], "image_digest": env["RUSTOK_MODULE_BUILD_JOB_IMAGE_DIGEST"],
        "job_id": "local-fixture-" + request["request_id"],
    }
    (Path(env["RUSTOK_MODULE_BUILD_OCI_RECEIPT_DIR"]) / "oci-job-receipt.json").write_bytes(compact(receipt))
    sys.stdout.buffer.write(raw_result)
