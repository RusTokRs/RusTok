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

async function postLifecycle(payload: LifecyclePayload): Promise<void> {
  const passwordConfirmation = payload.action === 'confirm-password-reset';
  let response: Response;
  try {
    response = await fetch('/api/rustok/auth-lifecycle', {
      method: 'POST',
      credentials: 'same-origin',
      mode: 'same-origin',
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

export async function signOutAfterEmailVerification(
  expectedSessionId: string
): Promise<void> {
  if (
    expectedSessionId.length !== 36 ||
    !/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(
      expectedSessionId
    ) ||
    expectedSessionId === '00000000-0000-0000-0000-000000000000'
  ) {
    throw new Error('The current session identity is unavailable.');
  }

  const response = await fetch('/api/auth/signout', {
    method: 'POST',
    credentials: 'same-origin',
    mode: 'same-origin',
    cache: 'no-store',
    redirect: 'error',
    headers: { 'x-rustok-expected-session-id': expectedSessionId },
    signal: AbortSignal.timeout(15_000)
  });

  let body: unknown;
  try {
    body = await response.json();
  } catch {
    throw new Error('Sign-out could not be confirmed.');
  }

  if (
    response.status !== 200 ||
    !body ||
    typeof body !== 'object' ||
    !('status' in body) ||
    body.status !== 'ok'
  ) {
    throw new Error('Sign-out could not be confirmed.');
  }
}
