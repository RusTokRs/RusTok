import {
  CSP_NONCE_HEADER,
  CSP_POLICY_HEADER,
  CSP_REPORT_ONLY_HEADER,
  buildStrictCsp,
  createCspNonce,
  hasDocumentCspIntent,
  shouldBypassCspForNonDocumentResource,
  stripCspRequestHeaders
} from '@rustok/next-security';

type AdminCspMode = 'off' | 'report-only' | 'enforce';

export function adminCspMode(production: boolean, strict: boolean): AdminCspMode {
  return strict ? 'enforce' : production ? 'report-only' : 'off';
}

/** API transport namespace owns API responses. Document-capable requests
 * elsewhere stay covered even with ambiguous/missing Accept and dotted URLs. */
export function adminDocumentCsp(
  pathname: string,
  incoming: Headers,
  production: boolean,
  strict: boolean
) {
  const headers = new Headers(incoming);
  stripCspRequestHeaders(headers);
  const mode = adminCspMode(production, strict);
  const api = pathname === '/api' || pathname.startsWith('/api/');
  // The rewritten upstream GraphQL and media endpoints retain the owner's
  // response headers (including the development GraphQL Playground policy).
  const ownedApi = ['/api/auth', '/api/graphql', '/api/rustok', '/api/media']
    .some(prefix => pathname === prefix || pathname.startsWith(prefix + '/'));
  if (mode === 'off' ||
      ownedApi ||
      (api && !hasDocumentCspIntent(incoming)) ||
      shouldBypassCspForNonDocumentResource(incoming)) {
    return { headers, policy: null };
  }

  const nonce = createCspNonce();
  const value = buildStrictCsp({ nonce, isDev: !production, host: 'admin' });
  headers.set(CSP_NONCE_HEADER, nonce);
  // Next's renderer parses the request CSP to nonce its own scripts even
  // when the response policy is deliberately report-only during rollout.
  headers.set(CSP_POLICY_HEADER, value);
  return {
    headers,
    policy: {
      name: mode === 'enforce' ? CSP_POLICY_HEADER : CSP_REPORT_ONLY_HEADER,
      value
    }
  };
}
