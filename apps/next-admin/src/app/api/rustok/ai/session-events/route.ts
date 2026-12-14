import { AI_SESSION_EVENTS_SUBSCRIPTION } from '@rustok/ai-admin/session-events';
import {
  isCanonicalSessionId,
  isSameOriginRequest,
  markAdminSessionAdmissionFailure
} from '@/shared/api/auth-session';
import {
  gatewaySessionHeaders,
  readBoundedBody,
  RUSTOK_API_BASE_URL
} from '@/shared/api/gateway-server';

export const runtime = 'nodejs';

const maxFrameBytes = 1024 * 1024;
const handshakeTimeoutMs = 10_000;
const operationId = 'ai-session-events';
const responseHeaders = { 'cache-control': 'no-store' };

type Frame = {
  type?: string;
  id?: string;
  payload?: {
    errors?: unknown[];
    data?: { aiSessionEvents?: { sessionId?: string } };
  };
};

function streamEvents(
  request: Request,
  headers: Headers,
  sessionId: string
): ReadableStream<Uint8Array> {
  const url = new URL(RUSTOK_API_BASE_URL + '/api/graphql/ws');
  url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:';
  const socket = new WebSocket(url, 'graphql-transport-ws');
  const encoder = new TextEncoder();
  let stop: (() => void) | undefined;

  return new ReadableStream<Uint8Array>(
    {
      start(controller) {
        let closed = false;
        let acknowledged = false;
        const timer = setTimeout(
          () => finish('AI event stream connection timed out.'),
          handshakeTimeoutMs
        );

        function finish(error?: string, cancelled = false) {
          if (closed) return;
          closed = true;
          clearTimeout(timer);
          request.signal.removeEventListener('abort', abort);
          socket.removeEventListener('open', initialize);
          socket.removeEventListener('message', receive);
          socket.removeEventListener('close', disconnect);
          socket.removeEventListener('error', disconnect);
          if (socket.readyState < WebSocket.CLOSING) socket.close();
          if (cancelled) return;
          if (error) {
            if ((controller.desiredSize ?? 0) <= 0) {
              controller.error(new Error(error));
              return;
            }
            controller.enqueue(
              encoder.encode(JSON.stringify({ error }) + '\n')
            );
          }
          controller.close();
        }

        function abort() {
          finish();
        }

        function disconnect() {
          finish('AI event stream disconnected.');
        }

        function initialize() {
          socket.send(
            JSON.stringify({
              type: 'connection_init',
              payload: {
                token: headers.get('authorization')?.slice('Bearer '.length),
                tenantSlug: headers.get('x-tenant-slug'),
                locale:
                  headers.get('x-rustok-effective-locale') ??
                  headers.get('accept-language') ??
                  undefined
              }
            })
          );
        }

        function receive(event: MessageEvent) {
          if (
            typeof event.data !== 'string' ||
            Buffer.byteLength(event.data) > maxFrameBytes
          ) {
            finish('AI event stream returned an invalid message.');
            return;
          }
          let frame: Frame;
          try {
            frame = JSON.parse(event.data);
          } catch {
            finish('AI event stream returned an invalid message.');
            return;
          }
          if (frame?.type === 'ping') {
            socket.send(
              JSON.stringify({ type: 'pong', payload: frame.payload })
            );
          } else if (frame?.type === 'connection_ack' && !acknowledged) {
            acknowledged = true;
            clearTimeout(timer);
            socket.send(
              JSON.stringify({
                id: operationId,
                type: 'subscribe',
                payload: {
                  query: AI_SESSION_EVENTS_SUBSCRIPTION,
                  variables: { sessionId }
                }
              })
            );
          } else if (acknowledged && frame?.id === operationId) {
            if (frame.type === 'complete') {
              finish();
            } else if (
              frame.type === 'error' ||
              frame.payload?.errors?.length
            ) {
              finish('AI session events are unavailable.');
            } else if (frame.type === 'next') {
              const payload = frame.payload?.data?.aiSessionEvents;
              if (payload?.sessionId !== sessionId) {
                finish('AI event stream returned an invalid session.');
              } else if ((controller.desiredSize ?? 0) <= 0) {
                finish('AI event stream exceeded its buffer.');
              } else {
                controller.enqueue(
                  encoder.encode(JSON.stringify({ event: payload }) + '\n')
                );
              }
            }
          }
        }

        stop = () => finish(undefined, true);
        if (request.signal.aborted) {
          finish();
        } else {
          request.signal.addEventListener('abort', abort, { once: true });
          socket.addEventListener('open', initialize);
          socket.addEventListener('message', receive);
          socket.addEventListener('close', disconnect);
          socket.addEventListener('error', disconnect);
        }
      },
      cancel() {
        stop?.();
      }
    },
    { highWaterMark: 8 }
  );
}

function errorResponse(
  status: number,
  code: string,
  message: string
): Response {
  return Response.json({ code, message }, { status, headers: responseHeaders });
}

export async function POST(request: Request): Promise<Response> {
  if (
    !isSameOriginRequest(
      request.url,
      request.headers.get('origin'),
      request.headers.get('referer')
    )
  ) {
    return errorResponse(
      403,
      'FORBIDDEN',
      'Cross-origin AI event requests are not allowed.'
    );
  }
  const contentType = request.headers
    .get('content-type')
    ?.split(';', 1)[0]
    .trim()
    .toLowerCase();
  if (contentType !== 'application/json') {
    return errorResponse(
      415,
      'BAD_USER_INPUT',
      'AI event requests require application/json.'
    );
  }
  const body = await readBoundedBody(request);
  if (body === null)
    return errorResponse(
      413,
      'PAYLOAD_TOO_LARGE',
      'AI event request is too large.'
    );

  let input: unknown;
  try {
    input = JSON.parse(body);
  } catch {
    return errorResponse(
      400,
      'BAD_USER_INPUT',
      'AI event requests require a session ID.'
    );
  }
  if (
    !input ||
    typeof input !== 'object' ||
    Object.keys(input).length !== 1 ||
    !('sessionId' in input) ||
    !isCanonicalSessionId(input.sessionId)
  ) {
    return errorResponse(
      400,
      'BAD_USER_INPUT',
      'A canonical AI session ID is required.'
    );
  }

  const admission = await gatewaySessionHeaders(request, {
    requireSession: true
  });
  if ('error' in admission) {
    const { status, code, message } = admission.error;
    return markAdminSessionAdmissionFailure(
      errorResponse(status, code, message),
      admission.error
    );
  }
  return new Response(
    streamEvents(request, admission.headers, input.sessionId),
    {
      headers: {
        ...responseHeaders,
        'content-type': 'application/x-ndjson; charset=utf-8',
        'x-accel-buffering': 'no'
      }
    }
  );
}
