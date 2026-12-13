import type { Session } from 'next-auth';
import { getSession, signIn } from 'next-auth/react';
import { v4 as newUuid } from 'uuid';
import {
  ADMIN_CREDENTIAL_RATE_LIMITED,
  isCanonicalSessionId
} from './auth-session.ts';

type CredentialInput = {
  action: 'login' | 'register';
  email: string;
  password: string;
  tenantSlug: string;
  name?: string;
};

type CredentialAcknowledgement = {
  ok?: boolean;
  status?: number;
  error?: string;
  code?: string;
  url?: string | null;
};

type CredentialDependencies = {
  newAttemptId(): string;
  submit(
    input: CredentialInput & { credentialAttemptId: string }
  ): Promise<CredentialAcknowledgement | undefined>;
  readSession(): Promise<Session | null>;
};

const browserCredentials: CredentialDependencies = {
  newAttemptId: newUuid,
  submit(input) {
    return signIn('credentials', {
      ...input,
      redirectTo: '/dashboard',
      redirect: false
    });
  },
  readSession() {
    return getSession({ broadcast: false });
  }
};

type CredentialOutcome =
  | { kind: 'rejected' }
  | { kind: 'rate-limited' }
  | { kind: 'unconfirmed' }
  | { kind: 'confirmed'; emailVerificationRequired: boolean };

/** Correlate the browser result. This is not proof of server-side authorization. */
export async function submitAdminCredentials(
  input: CredentialInput,
  dependencies = browserCredentials
): Promise<CredentialOutcome> {
  try {
    const credentialAttemptId = dependencies.newAttemptId();
    if (!isCanonicalSessionId(credentialAttemptId))
      return { kind: 'unconfirmed' };
    const result = await dependencies.submit({ ...input, credentialAttemptId });
    if (result?.status !== 200 || result.ok !== true) {
      return { kind: 'unconfirmed' };
    }
    // Auth.js presents a normal CredentialsSignin error with code "credentials".
    // Other framework errors and incomplete acknowledgements are not denials.
    if (result.error) {
      if (result.error === 'CredentialsSignin') {
        if (result.code === 'credentials') return { kind: 'rejected' };
        if (result.code === ADMIN_CREDENTIAL_RATE_LIMITED)
          return { kind: 'rate-limited' };
      }
      return { kind: 'unconfirmed' };
    }
    if (!result.url || result.code) {
      return { kind: 'unconfirmed' };
    }

    const user = (await dependencies.readSession())?.user;
    if (
      user?.credentialAttemptId !== credentialAttemptId ||
      user.tenantSlug !== input.tenantSlug ||
      !isCanonicalSessionId(user.id) ||
      !isCanonicalSessionId(user.tenantId) ||
      !isCanonicalSessionId(user.rustokSessionId) ||
      typeof user.emailVerificationRequired !== 'boolean'
    ) {
      return { kind: 'unconfirmed' };
    }

    return {
      kind: 'confirmed',
      emailVerificationRequired: user.emailVerificationRequired
    };
  } catch {
    // A transport failure does not reveal whether the owner completed the write.
    return { kind: 'unconfirmed' };
  }
}
