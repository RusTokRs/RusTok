import { CombinedGraphQLErrors, ServerError } from '@apollo/client/errors';
import {
  ApolloClient,
  gql,
  HttpLink,
  InMemoryCache
} from '@apollo/client/core';
import type { OperationVariables } from '@apollo/client/core';
import {
  ADMIN_GRAPHQL_DISPATCH_HEADER,
  ADMIN_SESSION_SIGN_IN_REQUIRED,
  ADMIN_SESSION_STATE_HEADER,
  RUSTOK_EXPECTED_SESSION_ID_HEADER,
  isCanonicalSessionId,
  type AdminGraphqlDispatch
} from './auth-session.ts';

const API_BASE_URL =
  typeof window === 'undefined'
    ? (process.env.RUSTOK_API_URL ??
      process.env.NEXT_PUBLIC_API_URL ??
      'http://127.0.0.1:5150')
    : (process.env.NEXT_PUBLIC_API_URL ?? 'http://localhost:5150');
const SERVER_GRAPHQL_URL = `${API_BASE_URL}/api/graphql`;
const CLIENT_GRAPHQL_URL = '/api/rustok/graphql';

interface GraphqlRequest<V> {
  query: string;
  variables?: V;
}

interface GraphqlResponse<T> {
  data?: T;
  errors?: Array<{
    message: string;
    extensions?: {
      code?: string;
      retryable?: boolean;
      outcome?: 'rejected' | 'unknown';
    };
  }>;
}

type ApolloExecutionResult<T> = {
  data?: T | null;
  error?: unknown;
};

export interface GraphqlRequestOptions {
  /** Optional browser intent fence; the BFF validates the current Auth.js lineage. */
  expectedSessionId?: string | null;
  /** Explicit frozen request locale; omitted callers retain host UI locale discovery. */
  locale?: string;
  graphqlUrl?: string;
  tenantId?: string | null;
}

export type AdminGraphqlExecutor = <V, T>(
  query: string,
  variables?: V,
  token?: string | null,
  tenantSlug?: string | null,
  options?: GraphqlRequestOptions
) => Promise<T>;

export interface GqlOpts {
  expectedSessionId?: string | null;
  locale?: string;
  graphql?: AdminGraphqlExecutor;
  token?: string | null;
  tenantSlug?: string | null;
  tenantId?: string | null;
  graphqlUrl?: string;
}

export class GraphqlError extends Error {
  public readonly code?: string;
  public readonly retryable?: boolean;
  public readonly outcome?: 'rejected' | 'unknown';
  constructor(
    message: string,
    code?: string,
    retryable?: boolean,
    outcome?: 'rejected' | 'unknown'
  ) {
    super(message);
    this.name = 'GraphqlError';
    this.code = code;
    this.retryable = retryable;
    this.outcome = outcome;
  }
}

export class AdminGraphqlGatewayError extends GraphqlError {
  public readonly status: number;
  public readonly dispatch: AdminGraphqlDispatch;

  constructor(
    message: string,
    code: string,
    status: number,
    dispatch: AdminGraphqlDispatch,
    retryable: boolean
  ) {
    // This describes only the current gateway dispatch. It cannot settle a
    // previously sent attempt or supply a domain owner's outcome.
    super(message, code, retryable);
    this.name = 'AdminGraphqlGatewayError';
    this.status = status;
    this.dispatch = dispatch;
  }
}

export class AdminSignInRequiredError extends AdminGraphqlGatewayError {
  constructor(dispatch: Exclude<AdminGraphqlDispatch, 'unknown'>) {
    super('Sign in again to continue.', 'UNAUTHORIZED', 401, dispatch, false);
    this.name = 'AdminSignInRequiredError';
  }
}

const sessionEvents = new EventTarget();
const SIGN_IN_REQUIRED_EVENT = 'sign-in-required';

/** Document-local UI notification only; the Rust owner still decides admission. */
export function subscribeAdminSignInRequired(
  expectedSessionId: string,
  onSignInRequired: () => void
): () => void {
  if (!isCanonicalSessionId(expectedSessionId)) return () => {};
  const listener = (event: Event) => {
    if ((event as CustomEvent<string>).detail === expectedSessionId) {
      onSignInRequired();
    }
  };
  sessionEvents.addEventListener(SIGN_IN_REQUIRED_EVENT, listener);
  return () =>
    sessionEvents.removeEventListener(SIGN_IN_REQUIRED_EVENT, listener);
}

function readGatewayError(error: ServerError): AdminGraphqlGatewayError | null {
  if (error.response.redirected) return null;

  const headers = error.response.headers;
  const dispatch = headers.get(ADMIN_GRAPHQL_DISPATCH_HEADER);
  if (
    (dispatch === 'not-forwarded' || dispatch === 'not-executed') &&
    error.statusCode === 401 &&
    headers.get(ADMIN_SESSION_STATE_HEADER) === ADMIN_SESSION_SIGN_IN_REQUIRED
  ) {
    return new AdminSignInRequiredError(dispatch);
  }
  if (dispatch !== 'not-forwarded' && dispatch !== 'unknown') return null;

  // Only the gateway's explicit marker makes a non-2xx body eligible.
  // Its errors are small, single-error receipts, never GraphQL partial data.
  if (error.bodyText.length > 4096) return null;
  const contentType = headers
    .get('content-type')
    ?.split(';', 1)[0]
    .trim()
    .toLowerCase();
  if (contentType !== 'application/json') return null;
  try {
    const body = JSON.parse(error.bodyText) as GraphqlResponse<unknown> | null;
    if (
      !body ||
      'data' in body ||
      !Array.isArray(body.errors) ||
      body.errors.length !== 1
    ) {
      return null;
    }
    const detail = body.errors[0];
    const extensions = detail?.extensions;
    if (
      typeof detail?.message !== 'string' ||
      !detail.message ||
      typeof extensions?.code !== 'string' ||
      !extensions.code ||
      typeof extensions.retryable !== 'boolean' ||
      (dispatch === 'unknown' && extensions.retryable)
    ) {
      return null;
    }
    return new AdminGraphqlGatewayError(
      detail.message,
      extensions.code,
      error.statusCode,
      dispatch,
      extensions.retryable
    );
  } catch {
    return null;
  }
}

/** Read the host-resolved admin UI locale from the rendered document. */
function getClientLocale(): string | undefined {
  if (typeof document === 'undefined') return undefined;
  return document.documentElement.lang || undefined;
}

function resolveGraphqlUrl(explicit?: string): string {
  if (typeof window !== 'undefined') return CLIENT_GRAPHQL_URL;
  return explicit ?? SERVER_GRAPHQL_URL;
}

const apolloClients = new Map<string, ApolloClient>();

function apolloClientFor(url: string): ApolloClient {
  const existing = apolloClients.get(url);
  if (existing) return existing;

  const client = new ApolloClient({
    // Apollo deduplicates in-flight queries by document and variables, not
    // request headers. This client is shared by URL across tenants and actors.
    queryDeduplication: false,
    cache: new InMemoryCache(),
    link: new HttpLink({
      uri: url,
      fetch
    }),
    defaultOptions: {
      query: {
        fetchPolicy: 'no-cache'
      },
      mutate: {
        fetchPolicy: 'no-cache'
      }
    }
  });
  apolloClients.set(url, client);
  return client;
}

function decodeBase64UrlJson(value: string): Record<string, unknown> | null {
  try {
    const normalized = value.replace(/-/g, '+').replace(/_/g, '/');
    const padded = normalized.padEnd(
      normalized.length + ((4 - (normalized.length % 4)) % 4),
      '='
    );
    const decoded =
      typeof atob === 'function'
        ? atob(padded)
        : Buffer.from(padded, 'base64').toString('utf8');
    return JSON.parse(decoded) as Record<string, unknown>;
  } catch {
    return null;
  }
}

function resolveTenantIdFromToken(token?: string | null): string | null {
  const payload = token?.split('.')[1];
  if (!payload) return null;

  const claims = decodeBase64UrlJson(payload);
  const tenantId = claims?.tenant_id ?? claims?.tenantId ?? claims?.tid;
  return typeof tenantId === 'string' && tenantId.length > 0 ? tenantId : null;
}

function resolveTenantIdFromVariables(variables: unknown): string | null {
  if (!variables || typeof variables !== 'object') return null;

  const tenantId = (variables as { tenantId?: unknown }).tenantId;
  return typeof tenantId === 'string' && tenantId.length > 0 ? tenantId : null;
}

function toApolloVariables<V>(
  variables: V | undefined
): OperationVariables | undefined {
  if (variables === undefined) return undefined;
  return variables as OperationVariables;
}

export async function graphqlRequest<V, T>(
  query: string,
  variables?: V,
  token?: string | null,
  tenantSlug?: string | null,
  options?: GraphqlRequestOptions
): Promise<T> {
  const isServerRequest = typeof window === 'undefined';
  const headers: Record<string, string> = {
    'Content-Type': 'application/json'
  };

  // Capture the actual request intent before awaiting a reply. Do not look
  // up a newer session when this response eventually arrives.
  const expectedSessionId = options?.expectedSessionId;
  if (!isServerRequest && expectedSessionId != null) {
    headers[RUSTOK_EXPECTED_SESSION_ID_HEADER] = expectedSessionId;
  }

  if (token && isServerRequest) {
    headers['Authorization'] = `Bearer ${token}`;
  }

  if (tenantSlug) {
    headers['X-Tenant-Slug'] = tenantSlug;
  }

  const tenantId =
    options?.tenantId ??
    resolveTenantIdFromVariables(variables) ??
    (isServerRequest ? resolveTenantIdFromToken(token) : null);
  if (tenantId) {
    headers['X-Tenant-ID'] = tenantId;
  }

  // Forward the admin UI locale so the server returns localised error messages.
  const locale = options?.locale ?? getClientLocale();
  if (locale) {
    headers['Accept-Language'] = locale;
  }

  const document = gql(query);
  const context = {
    headers,
    fetchOptions: {
      cache: 'no-store'
    } as RequestInit
  };
  const client = apolloClientFor(resolveGraphqlUrl(options?.graphqlUrl));
  const isMutation = query.trimStart().toLowerCase().startsWith('mutation');
  const apolloVariables = toApolloVariables(variables);
  const result = (
    isMutation
      ? await client.mutate<T>({
          mutation: document,
          errorPolicy: 'all',
          variables: apolloVariables,
          context
        })
      : await client.query<T>({
          query: document,
          errorPolicy: 'all',
          variables: apolloVariables,
          context
        })
  ) as ApolloExecutionResult<T>;

  // Keep proven gateway dispatch distinct from any owner outcome.
  if (!isServerRequest && ServerError.is(result.error)) {
    const gatewayError = readGatewayError(result.error);
    if (
      gatewayError instanceof AdminSignInRequiredError &&
      isCanonicalSessionId(expectedSessionId)
    ) {
      sessionEvents.dispatchEvent(
        new CustomEvent(SIGN_IN_REQUIRED_EVENT, { detail: expectedSessionId })
      );
    }
    if (gatewayError) throw gatewayError;
  }

  const json: GraphqlResponse<T> = {
    data: result.data ?? undefined,
    errors: (CombinedGraphQLErrors.is(result.error)
      ? result.error.errors
      : undefined
    )?.map((error) => ({
      message: error.message,
      extensions: error.extensions
    }))
  };

  if (result.error && (!json.errors || json.errors.length === 0)) {
    throw new GraphqlError('GraphQL request failed');
  }

  if (json.errors && json.errors.length > 0) {
    const err = json.errors[0];
    const code = err.extensions?.code;
    const resolvedCode =
      code ??
      (err.message.toLowerCase().includes('unauthorized')
        ? 'UNAUTHORIZED'
        : undefined);
    throw new GraphqlError(
      err.message,
      resolvedCode,
      err.extensions?.retryable,
      err.extensions?.outcome
    );
  }

  if (!json.data) {
    throw new GraphqlError('No data returned from GraphQL');
  }

  return json.data;
}
