type LifecyclePayload = {
  action:
    | 'request-verification'
    | 'confirm-verification'
    | 'request-password-reset'
    | 'confirm-password-reset'
    | 'accept-invite';
  tenantSlug: string;
  email?: string;
  token?: string;
  password?: string;
  name?: string;
};

export class AuthConfirmationUnconfirmedError extends Error {
  constructor() {
    super('The authentication confirmation could not be verified.');
    this.name = 'AuthConfirmationUnconfirmedError';
  }
}

type AuthConfirmationRejection =
  'unusable-token' | 'input' | 'rate-limited' | 'request';

export class AuthConfirmationRejectedError extends Error {
  readonly reason: AuthConfirmationRejection;

  constructor(status: number) {
    super(
      status === 401
        ? 'The token is invalid, expired, or has already been used.'
        : 'The authentication confirmation was rejected.'
    );
    this.name = 'AuthConfirmationRejectedError';
    this.reason =
      status === 401
        ? 'unusable-token'
        : status === 400 || status === 422
          ? 'input'
          : status === 429
            ? 'rate-limited'
            : 'request';
  }
}

async function postLifecycle(payload: LifecyclePayload): Promise<void> {
  const confirmation =
    payload.action.startsWith('confirm-') || payload.action === 'accept-invite';
  let response: Response;
  try {
    response = await fetch('/api/rustok/auth-lifecycle', {
      method: 'POST',
      // These are public token/email operations, never
      // browser-session operations. Keep the origin without the token-bearing URL.
      credentials: 'omit',
      mode: 'same-origin',
      referrerPolicy: 'origin',
      cache: 'no-store',
      redirect: 'error',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(payload),
      signal: AbortSignal.timeout(15_000)
    });
  } catch (error) {
    if (confirmation) throw new AuthConfirmationUnconfirmedError();
    throw error;
  }

  let body: unknown;
  try {
    body = await response.json();
  } catch {
    if (confirmation) throw new AuthConfirmationUnconfirmedError();
    throw new Error('The authentication service returned an invalid response.');
  }

  const acknowledgement =
    body && typeof body === 'object' && 'status' in body ? body.status : null;

  if (
    response.status !== 200 ||
    response.redirected ||
    acknowledgement !== 'ok'
  ) {
    if (
      confirmation &&
      (response.redirected ||
        response.status < 400 ||
        response.status >= 500 ||
        response.status === 408 ||
        response.status === 499 ||
        acknowledgement !== 'rejected')
    ) {
      throw new AuthConfirmationUnconfirmedError();
    }
    if (confirmation) throw new AuthConfirmationRejectedError(response.status);
    if (response.status === 401) {
      throw new Error(
        'The token is invalid, expired, or has already been used.'
      );
    }
    if (response.status === 400 || response.status === 422) {
      throw new Error(
        'Check the token and password requirements, then try again.'
      );
    }
    if (response.status === 429) {
      throw new Error('Too many requests. Please wait before trying again.');
    }
    throw new Error('The authentication request could not be completed.');
  }
}

export function requestEmailVerification(
  tenantSlug: string,
  email: string
): Promise<void> {
  return postLifecycle({
    action: 'request-verification',
    tenantSlug,
    email
  });
}

export function confirmEmailVerification(
  tenantSlug: string,
  token: string
): Promise<void> {
  return postLifecycle({
    action: 'confirm-verification',
    tenantSlug,
    token
  });
}

export function requestPasswordReset(
  tenantSlug: string,
  email: string
): Promise<void> {
  return postLifecycle({
    action: 'request-password-reset',
    tenantSlug,
    email
  });
}

export function confirmPasswordReset(
  tenantSlug: string,
  token: string,
  password: string
): Promise<void> {
  return postLifecycle({
    action: 'confirm-password-reset',
    tenantSlug,
    token,
    password
  });
}

export function acceptInvite(
  tenantSlug: string,
  token: string,
  password: string,
  name?: string
): Promise<void> {
  return postLifecycle({
    action: 'accept-invite',
    tenantSlug,
    token,
    password,
    name
  });
}
