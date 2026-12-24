"use client";

import { useDocumentCspNonce } from "@/shared/security/document-nonce";

/** The single reviewed style site; CSS is scoped on the server by PageBuilderContent. */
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
