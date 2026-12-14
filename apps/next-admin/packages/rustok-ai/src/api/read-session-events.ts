import {
  notifyAdminSessionState,
  RUSTOK_EXPECTED_SESSION_ID_HEADER
} from '@/shared/api/auth-session';

type StreamOptions<T> = {
  sessionId: string;
  expectedSessionId: string;
  tenantId: string;
  tenantSlug: string;
  locale?: string;
  signal: AbortSignal;
  onEvent: (event: T) => void;
};

export async function readAiSessionEvents<T>({
  sessionId,
  expectedSessionId,
  tenantId,
  tenantSlug,
  locale,
  signal,
  onEvent
}: StreamOptions<T>) {
  const headers = new Headers({
    'content-type': 'application/json',
    [RUSTOK_EXPECTED_SESSION_ID_HEADER]: expectedSessionId,
    'x-tenant-id': tenantId,
    'x-tenant-slug': tenantSlug
  });
  if (locale) headers.set('accept-language', locale);
  const response = await fetch('/api/rustok/ai/session-events', {
    method: 'POST',
    headers,
    body: JSON.stringify({ sessionId }),
    credentials: 'same-origin',
    cache: 'no-store',
    redirect: 'error',
    signal
  });
  if (!response.ok) {
    if (!signal.aborted) notifyAdminSessionState(response, expectedSessionId);
    throw new Error('AI event stream unavailable.');
  }
  if (!response.body) throw new Error('AI event stream unavailable.');
  const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
  let buffer = '';
  try {
    while (!signal.aborted) {
      const { done, value } = await reader.read();
      if (done) {
        if (buffer)
          throw new Error('AI event stream ended with an incomplete message.');
        return;
      }
      buffer += value;
      let boundary = buffer.indexOf('\n');
      while (boundary >= 0 && !signal.aborted) {
        const payload = JSON.parse(buffer.slice(0, boundary)) as {
          event?: T;
          error?: string;
        };
        buffer = buffer.slice(boundary + 1);
        if (payload.error) throw new Error(payload.error);
        if (payload.event) onEvent(payload.event);
        boundary = buffer.indexOf('\n');
      }
      if (buffer.length > 1_048_576) throw new Error('AI event was too large.');
    }
  } finally {
    // Cancellation closes the upstream subscription through the host route.
    void reader.cancel().catch(() => undefined);
    reader.releaseLock();
  }
}
