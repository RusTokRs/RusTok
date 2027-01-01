"use client";

import { createContext, useContext, useState, type ReactNode } from "react";

const DocumentNonceContext = createContext<{ nonce?: string } | null>(null);

/**
 * The document's CSP remains in force across Next client navigation. A later
 * RSC response has its own request nonce, but must not replace the nonce of the
 * already-loaded HTML document. Only the root layout supplies this value;
 * authored CSS is a same-origin external resource.
 */
export function DocumentNonceProvider({
  nonce,
  children,
}: {
  nonce?: string;
  children: ReactNode;
}) {
  const [documentNonce] = useState(() => ({ nonce }));
  return (
    <DocumentNonceContext.Provider value={documentNonce}>
      {children}
    </DocumentNonceContext.Provider>
  );
}

/** A standalone SSR consumer can still supply its own validated request nonce. */
export function useDocumentCspNonce(requestNonce?: string): string | undefined {
  const documentNonce = useContext(DocumentNonceContext);
  return documentNonce === null ? requestNonce : documentNonce.nonce;
}

/** Only host-serialized JSON-LD is passed through this non-executable script. */
export function DocumentJsonLd({
  json,
  requestNonce,
}: {
  json: string;
  requestNonce?: string;
}) {
  const nonce = useDocumentCspNonce(requestNonce);
  return (
    <script
      type="application/ld+json"
      nonce={nonce}
      dangerouslySetInnerHTML={{ __html: json }}
    />
  );
}
