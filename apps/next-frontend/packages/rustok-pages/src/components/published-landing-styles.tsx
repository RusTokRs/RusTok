"use client";

import { useDocumentCspNonce } from "@/shared/security/document-nonce";

/** The single reviewed authored-style site; empty CSS never reaches this component. */
export function PublishedLandingStyles({
  css,
  requestNonce,
}: {
  css: string;
  requestNonce?: string;
}) {
  const nonce = useDocumentCspNonce(requestNonce);
  return (
    <style
      data-fly-landing-styles="true"
      nonce={nonce}
      dangerouslySetInnerHTML={{ __html: css }}
    />
  );
}
