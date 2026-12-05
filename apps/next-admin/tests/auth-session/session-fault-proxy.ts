import {
  createServer,
  request,
  type IncomingMessage,
  type ServerResponse
} from 'node:http';

export const AUTH_E2E_PROXY_PORT = 3516;
export const AUTH_E2E_ADMIN_PORT = 3517;

const REFRESH_PATH = '/api/auth/session/refresh';
const LOGOUT_PATH = '/api/auth/session/logout';
const VERIFY_PATH = '/api/auth/verify/confirm';
const HOP_HEADERS = [
  'connection',
  'keep-alive',
  'proxy-authenticate',
  'proxy-authorization',
  'te',
  'trailer',
  'transfer-encoding',
  'upgrade',
  'proxy-connection'
];

function forwardingHeaders(message: IncomingMessage) {
  const headers = { ...message.headers };
  const connectionHeaders =
    headers.connection?.split(',').map((name) => name.trim().toLowerCase()) ??
    [];
  for (const name of [...HOP_HEADERS, ...connectionHeaders])
    delete headers[name];
  return headers;
}

function unavailable(response: ServerResponse) {
  if (!response.headersSent && !response.destroyed) {
    response.writeHead(502).end();
  } else {
    response.destroy();
  }
}

/** Loopback-only fault fixture for a real, disposable Rust API. It emits only
 * counters/statuses; credentials and response bodies are neither stored nor logged.
 */
export async function startSessionFaultProxy(backendOrigin: string) {
  let backend: URL;
  try {
    backend = new URL(backendOrigin);
  } catch {
    throw new Error('The auth test API requires a valid HTTP origin');
  }
  if (
    backendOrigin !== backend.origin ||
    backend.protocol !== 'http:' ||
    backend.hostname !== '127.0.0.1' ||
    !backend.port ||
    [AUTH_E2E_PROXY_PORT, AUTH_E2E_ADMIN_PORT].includes(Number(backend.port))
  ) {
    throw new Error(
      'The auth test API must be an HTTP origin on 127.0.0.1 with its own port'
    );
  }

  let fault: 'refresh' | 'logout' | 'verification-receipt' | undefined;
  let verificationReplies = 0;
  let firstArrival: (() => void) | undefined;
  let paired = false;
  let refreshRequests = 0;
  let dropReserved = false;
  let dropped = 0;
  const refreshStatuses: number[] = [];
  const logoutStatuses: number[] = [];

  async function forward(incoming: IncomingMessage, outgoing: ServerResponse) {
    const target = new URL(incoming.url ?? '/', backend);
    if (target.origin !== backend.origin) {
      outgoing.writeHead(400).end();
      return;
    }
    if (
      fault === 'verification-receipt' &&
      incoming.method === 'POST' &&
      target.pathname === VERIFY_PATH
    ) {
      // Synthetic receipt only: exercise the browser and BFF without
      // sending a test token to the real owner or needing a mailbox.
      incoming.resume();
      verificationReplies += 1;
      outgoing.writeHead(200, { 'content-type': 'application/json' });
      outgoing.end('{"status":"ok"}');
      return;
    }
    const refresh =
      fault !== undefined &&
      incoming.method === 'POST' &&
      target.pathname === REFRESH_PATH;
    const logout =
      fault !== undefined &&
      incoming.method === 'POST' &&
      target.pathname === LOGOUT_PATH;
    if (fault === 'refresh' && refresh && ++refreshRequests === 1) {
      // Neither browser request receives a new cookie until both old-cookie
      // requests have reached the real BFF-to-owner path.
      await new Promise<void>((resolve) => {
        const timer = setTimeout(() => {
          firstArrival = undefined;
          resolve();
        }, 4_000);
        firstArrival = () => {
          clearTimeout(timer);
          resolve();
        };
      });
    } else if (
      fault === 'refresh' &&
      refresh &&
      refreshRequests === 2 &&
      firstArrival
    ) {
      paired = true;
      firstArrival();
      firstArrival = undefined;
    }

    if (outgoing.destroyed) return;
    const upstream = request(target, {
      method: incoming.method,
      headers: { ...forwardingHeaders(incoming), host: backend.host }
    });
    outgoing.on('close', () => {
      if (!outgoing.writableFinished) upstream.destroy();
    });
    upstream.setTimeout(12_000, () => upstream.destroy());
    upstream.on('error', () => unavailable(outgoing));
    upstream.on('response', (ownerResponse) => {
      const status = ownerResponse.statusCode ?? 502;
      if (refresh) refreshStatuses.push(status);
      if (logout) logoutStatuses.push(status);
      ownerResponse.on('error', () => unavailable(outgoing));

      const shouldDrop =
        (fault === 'refresh' && refresh && paired) ||
        (fault === 'logout' && logout);
      if (shouldDrop && !dropReserved && status === 200) {
        // Withhold even the response headers. The real owner completed the
        // write; the BFF only observes a broken connection.
        dropReserved = true;
        ownerResponse.once('end', () => {
          dropped++;
          outgoing.destroy();
        });
        ownerResponse.resume();
        return;
      }

      outgoing.writeHead(status, forwardingHeaders(ownerResponse));
      ownerResponse.pipe(outgoing);
    });
    incoming.pipe(upstream);
  }

  const server = createServer((incoming, outgoing) => {
    void forward(incoming, outgoing).catch(() => unavailable(outgoing));
  });
  await new Promise<void>((resolve, reject) => {
    server.once('error', reject);
    server.listen(AUTH_E2E_PROXY_PORT, '127.0.0.1', () => {
      server.off('error', reject);
      resolve();
    });
  });

  return {
    arm(operation: NonNullable<typeof fault>) {
      fault = operation;
    },
    snapshot() {
      return {
        paired,
        dropped,
        verificationReplies,
        refreshStatuses: [...refreshStatuses],
        logoutStatuses: [...logoutStatuses]
      };
    },
    async close() {
      firstArrival?.();
      await new Promise<void>((resolve, reject) => {
        server.close((error) => (error ? reject(error) : resolve()));
        server.closeAllConnections();
      });
    }
  };
}
