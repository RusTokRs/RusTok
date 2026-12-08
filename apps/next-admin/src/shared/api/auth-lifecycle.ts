type LifecyclePayload = {
  action:
    | 'request-verification'
    | 'confirm-verification'
    | 'request-password-reset'
    | 'confirm-password-reset';
  tenantSlug: string;
  email?: string;
  token?: string;
  password?: string;
};

export class PasswordResetUnconfirmedError extends Error {
  constructor() {
    super('The password reset could not be confirmed.');
    this.name = 'PasswordResetUnconfirmedError';
  }
}

type PasswordResetRejection =
  | 'unusable-token'
  | 'input'
  | 'rate-limited'
  | 'request';

export class PasswordResetRejectedError extends Error {
  readonly reason: PasswordResetRejection;

  constructor(status: number) {
    super(
      status === 401
        ? 'The token is invalid, expired, or has already been used.'
        : 'The password reset request was rejected.'
    );
    this.name = 'PasswordResetRejectedError';
    this.reason =
      status === 401 ? 'unusable-token' :
      status === 400 || status === 422 ? 'input' :
      status === 429 ? 'rate-limited' : 'request';
  }
}

async function postLifecycle(payload: LifecyclePayload): Promise<void> {
  const passwordConfirmation = payload.action === 'confirm-password-reset';
  let response: Response;
  try {
    response = await fetch('/api/rustok/auth-lifecycle', {
      method: 'POST',
      // Recovery and verification are public token/email operations, never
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
    if (passwordConfirmation) throw new PasswordResetUnconfirmedError();
    throw error;
  }

  let body: unknown;
  try {
    body = await response.json();
  } catch {
    if (passwordConfirmation) throw new PasswordResetUnconfirmedError();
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
      passwordConfirmation &&
      (response.redirected ||
        response.status < 400 ||
        response.status >= 500 ||
        response.status === 408 ||
        acknowledgement !== 'rejected')
    ) {
      throw new PasswordResetUnconfirmedError();
    }
    if (passwordConfirmation) throw new PasswordResetRejectedError(response.status);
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
