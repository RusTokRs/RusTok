"""Invoke Magento's PHP client over loopback HTTPS against the Rust test router."""

import http.client
import os
from pathlib import Path
import shlex
import ssl
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


def proxy(upstream):
    class Gateway(BaseHTTPRequestHandler):
        def do_POST(self):
            size = int(self.headers.get("Content-Length", "0"))
            if size > 65536:
                self.send_error(413)
                return
            headers = {
                name: self.headers[name]
                for name in ("Authorization", "Content-Type", "Accept")
                if name in self.headers
            }
            conn = http.client.HTTPConnection(upstream, timeout=5)
            try:
                conn.request("POST", self.path, self.rfile.read(size), headers)
                result = conn.getresponse()
                body = result.read()
                self.send_response(result.status)
                for name in ("Content-Type", "Cache-Control"):
                    if result.getheader(name):
                        self.send_header(name, result.getheader(name))
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
            finally:
                conn.close()

        def log_message(self, _format, *_args):
            pass

    return Gateway


PHP_PROBE = r"""<?php
declare(strict_types=1);

use Dart\Productkeys\Model\Client;
use Dart\Productkeys\Model\RequestFailed;

[$script, $module, $origin] = $argv;
require $module . '/Model/RequestFailed.php';
require $module . '/Model/Client.php';

function check(bool $valid, string $test): void
{
    if (!$valid) {
        throw new RuntimeException($test);
    }
}

$client = new Client();
$token = $client->token($origin, '00000000-0000-4000-8000-000000000001', 'fixture-secret',
    'digital_keys:create digital_keys:resolve digital_keys:read');
check($client->available($origin, $token)['XBOX'] === 1, 'initial pool balance');
$invoice = [
    'invoice_id' => 'https-fixture-1', 'invoice_number' => 'fixture', 'order_id' => 'fixture-order',
    'store_id' => '1', 'lines' => [['line_id' => '1', 'pool' => 'XBOX', 'quantity' => 1]],
];
$receipt = $client->submit($origin, $token, $invoice);
check($client->submit($origin, $token, $invoice) === $receipt, 'receipt replay');
$keys = $client->delivery($origin, $token, $receipt);
check($keys === [['line_id' => '1', 'pool' => 'XBOX', 'product_key' => 'DEMO0-XBOX0-NOT00-REAL0-00001']],
    'test license from the vault');
check($client->delivery($origin, $token, $receipt) === $keys, 'key replay before acknowledgement');
$client->acknowledge($origin, $token, $receipt);
$client->acknowledge($origin, $token, $receipt);
try {
    $client->delivery($origin, $token, $receipt);
    throw new RuntimeException('keys could still be fetched after acknowledgement');
} catch (RequestFailed $error) {
    check(!$error->retryable, 'closed delivery was treated as retryable');
}
check($client->available($origin, $token)['XBOX'] === 0, 'pool balance after issue');
$report = array_column($client->poolReport($origin, $token, []), null, 'pool');
check($report['XBOX']['received'] === 1 && $report['XBOX']['sold'] === 1
    && $report['XBOX']['available'] === 0, 'Magento report after sale');
"""


def main():
    upstream = sys.argv[1]
    if not upstream.startswith("127.0.0.1:"):
        raise ValueError("the upstream must be the loopback test router")
    module = Path(os.environ["MAGENTO_PRODUCTKEYS_PATH"]).resolve(strict=True)
    php = os.environ.get("PHP_BIN", "php")
    php_args = shlex.split(os.environ.get("PHP_ARGS", ""))
    with tempfile.TemporaryDirectory(prefix="rustok-magento-probe-") as work:
        work = Path(work)
        ca = work / "ca.pem"
        ca_key = work / "ca.key"
        cert = work / "cert.pem"
        private = work / "key.pem"
        csr = work / "server.csr"
        extensions = work / "server.ext"
        extensions.write_text(
            "basicConstraints=critical,CA:FALSE\n"
            "keyUsage=critical,digitalSignature,keyEncipherment\n"
            "extendedKeyUsage=serverAuth\n"
            "subjectAltName=IP:127.0.0.1\n",
            encoding="ascii",
        )
        for args in [
            [
                "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
                "-subj", "/CN=RusToK Digital Keys local test CA",
                "-addext", "basicConstraints=critical,CA:TRUE",
                "-addext", "keyUsage=critical,keyCertSign,cRLSign",
                "-keyout", str(ca_key), "-out", str(ca),
            ],
            ["req", "-new", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=127.0.0.1",
             "-keyout", str(private), "-out", str(csr)],
            ["x509", "-req", "-days", "1", "-in", str(csr), "-CA", str(ca),
             "-CAkey", str(ca_key), "-CAcreateserial", "-extfile", str(extensions), "-out", str(cert)],
        ]:
            subprocess.run(
                ["openssl", *args], check=True, stdout=subprocess.DEVNULL,
                stderr=subprocess.PIPE, timeout=5,
            )
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(cert, private)
        script = work / "probe.php"
        script.write_text(PHP_PROBE, encoding="utf-8")
        with ThreadingHTTPServer(("127.0.0.1", 0), proxy(upstream)) as server:
            server.socket = context.wrap_socket(server.socket, server_side=True)
            server_thread = threading.Thread(target=server.serve_forever, daemon=True)
            server_thread.start()
            try:
                subprocess.run([
                    php, *php_args, "-d", f"curl.cainfo={ca}", "-d", "display_errors=stderr",
                    str(script), str(module), f"https://127.0.0.1:{server.server_port}",
                ], check=True, timeout=15)
            finally:
                server.shutdown()
                server_thread.join()


if __name__ == "__main__":
    main()
