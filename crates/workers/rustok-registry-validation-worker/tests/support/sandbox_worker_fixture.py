"""Test-only transparent TCP relay for a disposable external hardened worker.

TLS terminates at the actual worker, never at the relay. Pausing the relay
closes only this fixture's connections, not the shared worker or its process.
"""
import asyncio
import re
import subprocess
from urllib.parse import urlsplit

DIGEST = re.compile(r"sha256:[0-9a-f]{64}\Z")
TEST_PREFIX = "services::artifact_initial_admission::mounted_tests::"


def add_options(parser):
    parser.add_argument("--sandbox-worker-endpoint")
    parser.add_argument("--sandbox-worker-domain")
    for option in ("client-cert", "client-key", "server-ca"):
        # The caller supplies disposable TLS files; never infer them from an
        # ambient production deployment or put their contents on the command line.
        parser.add_argument(f"--sandbox-worker-{option}")
    parser.add_argument("--sandbox-worker-runtime", choices=("gvisor", "kata"))
    for option in ("image-digest", "binary-digest", "attestation-digest"):
        parser.add_argument(f"--sandbox-worker-{option}")


def validate_options(parser, args):
    import pathlib

    fields = (
        args.sandbox_worker_endpoint, args.sandbox_worker_domain,
        args.sandbox_worker_client_cert, args.sandbox_worker_client_key,
        args.sandbox_worker_server_ca, args.sandbox_worker_runtime,
        args.sandbox_worker_image_digest, args.sandbox_worker_binary_digest,
        args.sandbox_worker_attestation_digest,
    )
    alloy_ingress = args.owner_publication and args.server_test_binary
    if not alloy_ingress:
        if any(value is not None for value in fields):
            parser.error("sandbox worker options are only for --owner-publication --server-test-binary")
        return None
    if not all(fields):
        parser.error("Alloy server ingress requires every explicit sandbox worker endpoint, TLS, runtime and digest option")
    try:
        endpoint = urlsplit(args.sandbox_worker_endpoint)
        port = endpoint.port
        if (endpoint.scheme != "https" or not endpoint.hostname or not port
                or endpoint.username is not None or endpoint.password is not None
                or endpoint.path not in ("", "/") or endpoint.query or endpoint.fragment
                or any(c.isspace() for c in args.sandbox_worker_endpoint)):
            raise ValueError
    except ValueError:
        parser.error("sandbox worker endpoint must be an HTTPS origin with explicit port")
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9.-]*", args.sandbox_worker_domain):
        parser.error("sandbox worker domain must be an explicit TLS DNS name")
    for digest in fields[-3:]:
        if not DIGEST.fullmatch(digest):
            parser.error("sandbox worker digests must be canonical lowercase sha256 digests")
    for name in ("client_cert", "client_key", "server_ca"):
        attr = "sandbox_worker_" + name
        try:
            path = pathlib.Path(getattr(args, attr)).resolve(strict=True)
            if not path.is_file() or path.stat().st_size == 0:
                raise ValueError
        except (OSError, ValueError):
            parser.error(f"sandbox worker {name} must be a nonempty file")
        setattr(args, attr, str(path))
    return endpoint.hostname, port


def without_sandbox_environment(environment):
    return {key: value for key, value in environment.items()
            if not key.startswith(("RUSTOK_SANDBOX_", "RUSTOK_OWNER_SERVER_SANDBOX_"))}


def worker_environment(args, environment):
    return {
        **without_sandbox_environment(environment),
        "RUSTOK_SANDBOX_WORKER_ENDPOINT": args.sandbox_worker_endpoint,
        "RUSTOK_SANDBOX_SERVER_DOMAIN": args.sandbox_worker_domain,
        "RUSTOK_SANDBOX_CLIENT_CERT_PEM": args.sandbox_worker_client_cert,
        "RUSTOK_SANDBOX_CLIENT_KEY_PEM": args.sandbox_worker_client_key,
        "RUSTOK_SANDBOX_SERVER_CA_PEM": args.sandbox_worker_server_ca,
        "RUSTOK_OWNER_SERVER_SANDBOX_RUNTIME": args.sandbox_worker_runtime,
        "RUSTOK_OWNER_SERVER_SANDBOX_IMAGE_DIGEST": args.sandbox_worker_image_digest,
        "RUSTOK_OWNER_SERVER_SANDBOX_BINARY_DIGEST": args.sandbox_worker_binary_digest,
        "RUSTOK_OWNER_SERVER_SANDBOX_ATTESTATION_DIGEST": args.sandbox_worker_attestation_digest,
    }


def require_exact_test(binary, name, environment, repo):
    result = subprocess.run([str(binary), "--list", "--exact", name],
                            env=environment, cwd=repo, check=True, timeout=15,
                            text=True, stdout=subprocess.PIPE)
    if result.stdout.splitlines().count(f"{name}: test") != 1:
        raise RuntimeError(f"fixture binary does not contain exact test {name}")


def preflight(args, environment, repo):
    env = worker_environment(args, environment)
    require_exact_test(args.server_test_binary,
                       TEST_PREFIX + "published_alloy_worker_preflight", env, repo)
    subprocess.run([str(args.server_test_binary), "--ignored", "--nocapture", "--exact",
                    TEST_PREFIX + "published_alloy_worker_preflight"],
                   env=env, cwd=repo, check=True, timeout=45)


class SandboxRelay:
    def __init__(self, upstream):
        self.upstream = upstream
        self.blocked = False
        self.connections = {}

    async def __aenter__(self):
        self.server = await asyncio.start_server(self.accept, "127.0.0.1", 0)
        self.endpoint = f"https://127.0.0.1:{self.server.sockets[0].getsockname()[1]}"
        return self

    async def __aexit__(self, *_):
        self.server.close()
        await self.server.wait_closed()
        await self.pause()

    def accept(self, reader, writer):
        if self.blocked:
            writer.close()
            return
        task = asyncio.create_task(self.connection(reader, writer))
        self.connections[task] = writer
        task.add_done_callback(lambda done: self.connections.pop(done, None))

    async def pause(self):
        self.blocked = True
        active = list(self.connections.items())
        for task, writer in active:
            # Even a connection task cancelled before its first instruction
            # must have its accepted socket closed.
            writer.transport.abort()
            task.cancel()
        await asyncio.gather(*(task for task, _ in active), return_exceptions=True)

    async def connection(self, incoming, client):
        upstream = None
        pumps = []
        try:
            response, upstream = await asyncio.wait_for(asyncio.open_connection(*self.upstream), 5)
            async def pump(source, target):
                while data := await source.read(65536):
                    target.write(data)
                    await target.drain()
            pumps = [asyncio.create_task(pump(incoming, upstream)),
                     asyncio.create_task(pump(response, client))]
            await asyncio.wait(pumps, return_when=asyncio.FIRST_COMPLETED)
        except (OSError, TimeoutError):
            # A dead upstream is a broken transport, not local success.
            pass
        finally:
            for pump_task in pumps:
                pump_task.cancel()
            if upstream:
                upstream.transport.abort()
            client.transport.abort()
            await asyncio.gather(*pumps, return_exceptions=True)

    async def control(self, request_file):
        ack = request_file.with_suffix(".ack")
        last = None
        while True:
            if request_file.exists():
                command = request_file.read_text()
                if command != last:
                    if command == "pause" and last is None:
                        await self.pause()
                    elif command == "resume" and last == "pause":
                        self.blocked = False
                    else:
                        raise RuntimeError("unexpected fixture relay control transition")
                    # Only acknowledge after all old streams have been closed.
                    ack.write_text(command)
                    last = command
            await asyncio.sleep(0.025)


async def run_ingress(command, environment, repo, root, upstream):
    async with SandboxRelay(upstream) as relay:
        request_file = root / "sandbox-relay.request"
        env = {**environment, "RUSTOK_SANDBOX_WORKER_ENDPOINT": relay.endpoint,
               "RUSTOK_OWNER_SERVER_SANDBOX_FAULT_CONTROL": str(request_file)}
        process = await asyncio.create_subprocess_exec(*command, cwd=repo, env=env)
        completed = asyncio.create_task(process.wait())
        controller = asyncio.create_task(relay.control(request_file))
        try:
            done, _ = await asyncio.wait((completed, controller), timeout=240,
                                         return_when=asyncio.FIRST_COMPLETED)
            if controller in done:
                controller.result()
                raise RuntimeError("fixture relay controller stopped unexpectedly")
            if completed not in done:
                raise TimeoutError("mounted Alloy ingress deadline exceeded")
            if completed.result() != 0:
                raise subprocess.CalledProcessError(completed.result(), command)
            ack = request_file.with_suffix(".ack")
            if not ack.is_file() or ack.read_text() != "resume":
                raise RuntimeError("mounted Alloy ingress did not exercise transport interruption")
        finally:
            controller.cancel()
            await asyncio.gather(controller, return_exceptions=True)
            if process.returncode is None:
                try:
                    process.kill()
                except ProcessLookupError:
                    # The child may already have exited while the asyncio
                    # process watcher is delivering its completion.
                    pass
                await completed
