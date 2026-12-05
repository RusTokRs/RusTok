import type { Session } from 'next-auth';
import { getSession, signIn } from 'next-auth/react';
import { v4 as newUuid } from 'uuid';
import { isCanonicalSessionId } from './auth-session.ts';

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
    if (result?.error) return { kind: 'rejected' };
    if (result?.status !== 200 || result.ok !== true || !result.url) {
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
