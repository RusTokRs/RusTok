"""Exercise the Notifications PostgreSQL test against an isolated TLS SMTP peer."""

from concurrent.futures import ThreadPoolExecutor
from email import policy
from email.parser import BytesParser
import json
import os
from pathlib import Path
import socket
import ssl
import subprocess
from tempfile import TemporaryDirectory


REPO = Path(__file__).resolve().parents[5]
TEST_TARGET = "persistence_postgres"


def build_test():
    build = subprocess.run(
        ["cargo", "test", "--locked", "-p", "rustok-notifications", "--test",
         TEST_TARGET, "--no-run", "--message-format=json-render-diagnostics"],
        cwd=REPO, check=True, stdout=subprocess.PIPE, text=True,
    )
    for line in build.stdout.splitlines():
        artifact = json.loads(line)
        if (artifact.get("reason") == "compiler-artifact"
                and artifact["target"]["name"] == TEST_TARGET
                and artifact["target"]["kind"] == ["test"]
                and artifact["executable"]):
            return artifact["executable"]
    raise RuntimeError(f"Cargo did not report the {TEST_TARGET} test executable")


def make_tls(root):
    def openssl(*args):
        subprocess.run(["openssl", *args], cwd=root, check=True, capture_output=True)

    openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
            "-subj", "/CN=RusToK test CA", "-addext", "basicConstraints=critical,CA:TRUE",
            "-keyout", "ca.key", "-out", "ca.pem")
    openssl("req", "-new", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=localhost",
            "-keyout", "server.key", "-out", "server.csr")
    (root / "extensions").write_text(
        "subjectAltName=DNS:localhost\nbasicConstraints=critical,CA:FALSE\n"
        "extendedKeyUsage=serverAuth\n", encoding="ascii",
    )
    openssl("x509", "-req", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "ca.key",
            "-CAcreateserial", "-days", "1", "-extfile", "extensions", "-out", "server.pem")
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(root / "server.pem", root / "server.key")
    return tls


def receive(listener, tls):
    for acknowledge in (True, False):
        conn, _ = listener.accept()
        with conn:
            conn.settimeout(5)
            with tls.wrap_socket(conn, server_side=True) as peer, peer.makefile("rb") as reader:
                peer.sendall(b"220 localhost test SMTP\r\n")
                for command, response in (
                    (b"EHLO ", b"250-localhost\r\n250 8BITMIME\r\n"),
                    (b"MAIL FROM:", b"250 sender accepted\r\n"),
                    (b"RCPT TO:", b"250 recipient accepted\r\n"),
                    (b"DATA\r\n", b"354 send message\r\n"),
                ):
                    assert reader.readline(4096).startswith(command), command
                    peer.sendall(response)
                lines = []
                for _ in range(128):
                    line = reader.readline(4096)
                    if line == b".\r\n":
                        break
                    assert line and line.endswith(b"\r\n"), "incomplete SMTP message"
                    lines.append(line)
                else:
                    raise AssertionError("missing SMTP message terminator")
                message = BytesParser(policy=policy.default).parsebytes(b"".join(lines))
                assert str(message["To"]) == "recipient@example.test"
                assert str(message["Subject"]) == "Вас упомянули на форуме"
                assert "https://example.test/ru/notifications" in message.get_body(
                    preferencelist=("plain",),
                ).get_content()
                if acknowledge:
                    peer.sendall(b"250 message accepted\r\n")
                    assert reader.readline(4096) == b"QUIT\r\n"
                    peer.sendall(b"221 goodbye\r\n")
    print("SMTP received both test messages and acknowledged only the first", flush=True)


def main():
    db = os.environ.get("NOTIFICATIONS_TEST_DATABASE_URL", "")
    if not db.startswith(("postgres://", "postgresql://")):
        raise SystemExit("Set NOTIFICATIONS_TEST_DATABASE_URL to an isolated PostgreSQL database")
    executable = build_test()
    with TemporaryDirectory(prefix="rustok-mention-smtp-") as work, socket.socket() as listener:
        root = Path(work)
        tls = make_tls(root)
        listener.bind(("127.0.0.1", 0))
        listener.listen()
        listener.settimeout(10)
        env = dict(os.environ, RUSTOK_MENTION_SMTP_TEST_PORT=str(listener.getsockname()[1]),
                   RUSTOK_MENTION_SMTP_TEST_CA=str(root / "ca.pem"))
        with ThreadPoolExecutor(max_workers=1) as pool:
            peer = pool.submit(receive, listener, tls)
            subprocess.run([executable], cwd=REPO, env=env, timeout=30, check=True)
            peer.result()


if __name__ == "__main__":
    main()
