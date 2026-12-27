import NextAuth, { CredentialsSignin } from 'next-auth';
import Credentials from 'next-auth/providers/credentials';
import { fetchCurrentTenant } from '@/shared/api/tenant-api';
import {
  ADMIN_CREDENTIAL_RATE_LIMITED,
  ADMIN_CREDENTIAL_UNCONFIRMED,
  handleConfirmedLogout,
  isCanonicalSessionId
} from '@/shared/api/auth-session';
import { prepareAuthJsLogoutCookies } from '@/shared/api/auth-logout-cookies';
import {
  createRustokSession,
  persistRustokSessionCookies,
  prepareRustokLogoutCookies,
  readRustokSessionCookies,
  revokeRustokSession,
  RustokSessionError
} from '@/shared/api/auth-server';

class CredentialRateLimited extends CredentialsSignin {
  code = ADMIN_CREDENTIAL_RATE_LIMITED;
}

class CredentialOutcomeUnconfirmed extends CredentialsSignin {
  code = ADMIN_CREDENTIAL_UNCONFIRMED;
}

function asString(value: unknown): string | null {
  return typeof value === 'string' ? value : null;
}

const { handlers, signIn, auth } = NextAuth({
  providers: [
    Credentials({
      credentials: {
        action: { label: 'Action', type: 'text' },
        credentialAttemptId: { label: 'Attempt', type: 'text' },
        email: { label: 'Email', type: 'email' },
        password: { label: 'Password', type: 'password' },
        name: { label: 'Name', type: 'text' },
        tenantSlug: { label: 'Workspace', type: 'text' }
      },
      authorize: async (credentials, request) => {
        const rawAction = asString(credentials?.action);
        if (rawAction && rawAction !== 'login' && rawAction !== 'register') {
          return null;
        }

        const action = rawAction === 'register' ? 'register' : 'login';
        const email = asString(credentials?.email)?.trim() ?? '';
        const password = asString(credentials?.password) ?? '';
        const tenantSlug = asString(credentials?.tenantSlug)?.trim() ?? '';
        const name = asString(credentials?.name)?.trim() || undefined;

        if (!email || !password || !tenantSlug) return null;
        const attempt = credentials?.credentialAttemptId;
        if (attempt !== undefined && !isCanonicalSessionId(attempt))
          return null;
        const credentialAttemptId = attempt ?? null;

        let issued: Awaited<ReturnType<typeof createRustokSession>> | null =
          null;

        try {
          issued = await createRustokSession({
            action,
            email,
            password,
            tenantSlug,
            name,
            request
          });

          // Email verification is enforced by the API's protected extractors.
          // An unverified registration cannot call the current-tenant endpoint yet;
          // the signed session response already carries the tenant identity.
          if (!issued.user.emailVerificationRequired) {
            const tenant = await fetchCurrentTenant(
              issued.accessToken,
              tenantSlug
            );
            if (tenant && tenant.id !== issued.tenantId) {
              throw new Error('Tenant identity mismatch');
            }
          }
          await persistRustokSessionCookies(issued);

          return {
            id: issued.user.id,
            email: issued.user.email,
            name: issued.user.name,
            role: issued.user.role,
            status: issued.user.status,
            emailVerificationRequired: issued.user.emailVerificationRequired,
            tenantSlug,
            tenantId: issued.tenantId,
            rustokSessionId: issued.sessionId,
            credentialAttemptId
          };
        } catch (error) {
          if (
            !issued &&
            error instanceof RustokSessionError &&
            error.outcome === 'rejected'
          ) {
            if (error.status === 429) throw new CredentialRateLimited();
            return null;
          }

          if (issued) {
            try {
              await revokeRustokSession(
                issued.refreshCredential,
                tenantSlug,
                issued.sessionId,
                issued.tenantId
              );
            } catch {
              console.warn(
                'Rustok session cleanup failed after credential establishment'
              );
            }
          }

          // A lost owner reply or failure while publishing the new session
          // is not a password rejection. Do not clear any previous session or
          // expose owner diagnostics through the Auth.js error redirect.
          throw new CredentialOutcomeUnconfirmed();
        }
      }
    })
  ],
  callbacks: {
    jwt({ token, user }) {
      if (user) {
        token.id = user.id ?? '';
        token.credentialAttemptId = isCanonicalSessionId(
          user.credentialAttemptId
        )
          ? user.credentialAttemptId
          : null;
        token.role = String(user.role ?? '');
        token.status = String(user.status ?? '');
        token.emailVerificationRequired =
          user.emailVerificationRequired === true;
        token.tenantSlug =
          typeof user.tenantSlug === 'string' ? user.tenantSlug : null;
        token.tenantId =
          typeof user.tenantId === 'string' ? user.tenantId : null;
        token.rustokSessionId =
          typeof user.rustokSessionId === 'string'
            ? user.rustokSessionId
            : null;
      }

      return token;
    },
    session({ session, token }) {
      session.user.id = String(token.id ?? '');
      session.user.credentialAttemptId = isCanonicalSessionId(
        token.credentialAttemptId
      )
        ? token.credentialAttemptId
        : null;
      session.user.role = String(token.role ?? '');
      session.user.status = String(token.status ?? '');
      // A legacy JWT without an explicit verification claim must not be
      // promoted to a verified session. Require a fresh credential sign-in.
      session.user.emailVerificationRequired =
        token.emailVerificationRequired !== false;
      session.user.tenantSlug =
        typeof token.tenantSlug === 'string' ? token.tenantSlug : null;
      session.user.tenantId =
        typeof token.tenantId === 'string' ? token.tenantId : null;
      session.user.rustokSessionId =
        typeof token.rustokSessionId === 'string'
          ? token.rustokSessionId
          : null;
      if (typeof token.name === 'string') {
        session.user.name = token.name;
      }
      // Browser identity reads do not renew the JWT. Return the existing
      // identity with its decoded expiry rather than Auth.js's proposed renewal.
      return typeof token.exp === 'number'
        ? { ...session, expires: new Date(token.exp * 1000).toISOString() }
        : session;
    }
  },
  pages: {
    signIn: '/auth/sign-in'
  },
  session: {
    strategy: 'jwt',
    maxAge: 30 * 24 * 60 * 60
  }
});

export { handlers, signIn, auth };

export async function confirmedSignOut(request: Request): Promise<Response> {
  return handleConfirmedLogout(request, {
    async readIdentity() {
      const session = await auth();
      return session?.user
        ? {
            sessionId: session.user.rustokSessionId,
            tenantId: session.user.tenantId,
            tenantSlug: session.user.tenantSlug
          }
        : null;
    },
    readCookies: readRustokSessionCookies,
    revoke: revokeRustokSession,
    async prepareCookieCleanup() {
      const authJsExpirations = await prepareAuthJsLogoutCookies(
        request,
        handlers
      );
      return [...authJsExpirations, ...prepareRustokLogoutCookies()];
    }
  });
}
