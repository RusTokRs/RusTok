"""Scoped tests of the external worker fixture boundary, not worker isolation."""
import argparse
import asyncio
import contextlib
import importlib.util
import io
import os
import subprocess
import sys
from pathlib import Path
import ssl
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
SUPPORT = ROOT / "crates/workers/rustok-registry-validation-worker/tests/support"


def load(name):
    spec = importlib.util.spec_from_file_location(name, SUPPORT / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


sandbox = load("sandbox_worker_fixture")
tls_fixture = load("run_private_registry_pull_fixture")


class WorkerOptionsTest(unittest.TestCase):
    def setUp(self):
        self.root = tempfile.TemporaryDirectory()
        self.addCleanup(self.root.cleanup)
        files = []
        for name in ("client-cert", "client-key", "server-ca"):
            path = Path(self.root.name) / name
            path.write_text("fixture input")
            files += [f"--sandbox-worker-{name}", str(path)]
        self.parser = argparse.ArgumentParser()
        self.parser.add_argument("--owner-publication", action="store_true")
        self.parser.add_argument("--server-test-binary")
        sandbox.add_options(self.parser)
        self.valid = [
            "--owner-publication", "--server-test-binary", "server-test",
            "--sandbox-worker-endpoint", "https://worker.example:8443",
            "--sandbox-worker-domain", "worker.example",
            "--sandbox-worker-runtime", "gvisor",
        ] + files
        for label, byte in (("image", "a"), ("binary", "b"), ("attestation", "c")):
            self.valid += [f"--sandbox-worker-{label}-digest", "sha256:" + byte * 64]

    def parse(self, argv):
        args = self.parser.parse_args(argv)
        return args, sandbox.validate_options(self.parser, args)

    def assert_rejected(self, argv):
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            self.parse(argv)

    def test_no_worker_needed_for_existing_standalone_or_wasm_modes(self):
        self.assertIsNone(self.parse([])[1])
        self.assertIsNone(self.parse(["--owner-publication"])[1])
        self.assertIsNone(self.parse(["--server-test-binary", "server-test"])[1])

    def test_alloy_requires_all_pins_and_explicit_files(self):
        self.assert_rejected(["--owner-publication", "--server-test-binary", "server-test"])
        for option in ("--sandbox-worker-domain", "--sandbox-worker-client-key",
                       "--sandbox-worker-runtime", "--sandbox-worker-image-digest",
                       "--sandbox-worker-binary-digest", "--sandbox-worker-attestation-digest"):
            i = self.valid.index(option)
            self.assert_rejected(self.valid[:i] + self.valid[i + 2:])

    def test_reject_worker_options_for_non_alloy_ingress(self):
        self.assert_rejected(self.valid[1:])
        self.assert_rejected(self.valid[:1] + self.valid[3:])

    def test_reject_non_tls_or_unreviewed_endpoint_and_malformed_identity(self):
        for endpoint in ("http://worker.example:8443", "https://worker.example",
                         "https://worker.example:8443/path", "https://u:p@worker.example:8443",
                         "https://worker.example:8443?other=1"):
            argv = self.valid.copy()
            argv[argv.index("--sandbox-worker-endpoint") + 1] = endpoint
            self.assert_rejected(argv)
        argv = self.valid.copy()
        argv[argv.index("--sandbox-worker-image-digest") + 1] = "sha256:" + "A" * 64
        self.assert_rejected(argv)
        argv = self.valid.copy()
        argv[argv.index("--sandbox-worker-client-key") + 1] = str(Path(self.root.name) / "missing")
        self.assert_rejected(argv)

    def test_explicit_worker_environment_replaces_ambient_worker_configuration(self):
        args, address = self.parse(self.valid)
        self.assertEqual(address, ("worker.example", 8443))
        ambient = {"RUSTOK_SANDBOX_WORKER_ENDPOINT": "https://wrong.example:443",
                   "RUSTOK_SANDBOX_UNUSED": "wrong",
                   "RUSTOK_OWNER_SERVER_SANDBOX_FAULT_CONTROL": "wrong",
                   "RUSTOK_OWNER_SERVER_PAYLOAD_KIND": "rhai"}
        env = sandbox.worker_environment(args, ambient)
        self.assertEqual(env["RUSTOK_SANDBOX_WORKER_ENDPOINT"], "https://worker.example:8443")
        self.assertEqual(env["RUSTOK_SANDBOX_SERVER_DOMAIN"], "worker.example")
        self.assertEqual(env["RUSTOK_OWNER_SERVER_SANDBOX_BINARY_DIGEST"], "sha256:" + "b" * 64)
        self.assertNotIn("RUSTOK_SANDBOX_UNUSED", env)
        self.assertNotIn("RUSTOK_OWNER_SERVER_SANDBOX_FAULT_CONTROL", env)
        self.assertEqual(env["RUSTOK_OWNER_SERVER_PAYLOAD_KIND"], "rhai")
        self.assertEqual(sandbox.without_sandbox_environment(ambient),
                         {"RUSTOK_OWNER_SERVER_PAYLOAD_KIND": "rhai"})

    def test_stale_test_binary_is_not_a_successful_preflight(self):
        name = sandbox.TEST_PREFIX + "published_alloy_worker_preflight"
        with patch.object(sandbox.subprocess, "run") as run:
            run.return_value.stdout = "0 tests, 0 benchmarks\n"
            with self.assertRaises(RuntimeError):
                sandbox.require_exact_test("server-test", name, {}, ROOT)
            run.return_value.stdout = f"{name}: test\n\n1 test, 0 benchmarks\n"
            sandbox.require_exact_test("server-test", name, {}, ROOT)


class RelayTest(unittest.IsolatedAsyncioTestCase):
    async def test_real_mutual_tls_passes_through_and_only_fixture_connections_are_interrupted(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            # This is an echo endpoint, not a fake sandbox worker identity.
            await asyncio.to_thread(tls_fixture.generate_tls, root)
            server_tls = ssl.create_default_context(ssl.Purpose.CLIENT_AUTH)
            server_tls.load_cert_chain(root / "worker.pem", root / "worker.key")
            server_tls.load_verify_locations(root / "ca.pem")
            server_tls.verify_mode = ssl.CERT_REQUIRED
            client_tls = ssl.create_default_context(cafile=root / "ca.pem")
            client_tls.load_cert_chain(root / "allowed.pem", root / "allowed.key")
            peer_count = 0

            async def echo(reader, writer):
                nonlocal peer_count
                self.assertIsNotNone(writer.get_extra_info("peercert"))
                peer_count += 1
                try:
                    while data := await reader.read(4096):
                        writer.write(data)
                        await writer.drain()
                except OSError:
                    # Intentional TCP relay interruption.
                    pass
                finally:
                    writer.close()

            async def connect(port):
                return await asyncio.wait_for(asyncio.open_connection(
                    "127.0.0.1", port, ssl=client_tls, server_hostname="localhost"), 5)

            async def exchange(reader, writer):
                writer.write(b"fixture bytes")
                await writer.drain()
                self.assertEqual(await asyncio.wait_for(reader.readexactly(13), 5), b"fixture bytes")

            async with await asyncio.start_server(echo, "127.0.0.1", 0, ssl=server_tls) as upstream:
                port = upstream.sockets[0].getsockname()[1]
                direct_reader, direct_writer = await connect(port)
                async with sandbox.SandboxRelay(("127.0.0.1", port)) as relay:
                    relay_port = relay.server.sockets[0].getsockname()[1]
                    request = root / "relay.request"
                    control = asyncio.create_task(relay.control(request))
                    async def change(command):
                        request.write_text(command)
                        async with asyncio.timeout(5):
                            while not request.with_suffix(".ack").exists() or request.with_suffix(".ack").read_text() != command:
                                await asyncio.sleep(0.025)
                    try:
                        reader, writer = await connect(relay_port)
                        await exchange(reader, writer)
                        self.assertEqual(peer_count, 2)
                        await change("pause")
                        try:
                            self.assertEqual(await asyncio.wait_for(reader.read(1), 5), b"")
                        except (ConnectionError, ssl.SSLError):
                            pass
                        writer.close()
                        with self.assertRaises((OSError, ssl.SSLError)):
                            await connect(relay_port)
                        await exchange(direct_reader, direct_writer)
                        self.assertEqual(peer_count, 2)
                        await change("resume")
                        resumed_reader, resumed_writer = await connect(relay_port)
                        await exchange(resumed_reader, resumed_writer)
                        self.assertEqual(peer_count, 3)
                        resumed_writer.close()
                    finally:
                        control.cancel()
                        await asyncio.gather(control, return_exceptions=True)
                        direct_writer.close()


    async def test_ingress_driver_requires_observed_pause_resume(self):
        # Exercise the subprocess and control handshake, not a fake worker.
        child = """import os, pathlib, time
request = pathlib.Path(os.environ['RUSTOK_OWNER_SERVER_SANDBOX_FAULT_CONTROL'])
for command in ('pause', 'resume'):
    temporary = request.with_suffix('.tmp')
    temporary.write_text(command)
    temporary.rename(request)
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        ack = request.with_suffix('.ack')
        if ack.is_file() and ack.read_text() == command:
            break
        time.sleep(0.025)
    else:
        raise RuntimeError('missing fixture ack')
"""
        with tempfile.TemporaryDirectory() as directory:
            await sandbox.run_ingress([sys.executable, "-c", child], os.environ,
                                      ROOT, Path(directory), ("127.0.0.1", 1))
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaisesRegex(RuntimeError, "did not exercise"):
                await sandbox.run_ingress([sys.executable, "-c", "pass"], os.environ,
                                          ROOT, Path(directory), ("127.0.0.1", 1))

    async def test_ingress_driver_propagates_failed_child(self):
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaises(subprocess.CalledProcessError) as error:
                await sandbox.run_ingress([sys.executable, "-c", "raise SystemExit(7)"],
                                          os.environ, ROOT, Path(directory), ("127.0.0.1", 1))
            self.assertEqual(error.exception.returncode, 7)


if __name__ == "__main__":
    unittest.main()
