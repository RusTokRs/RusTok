/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

"use client";

import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { Copy } from "lucide-react";
import { Button } from "@/shared/ui/base/button";
import { Input, Label } from "@rustok/ui-controls";
import { useTranslations } from "@rustok/next-fluent/client";
import { productShareUrl } from "../catalog/share";

type ShareResult =
  | { status: "copied" | "unavailable" }
  | { status: "manual"; url: string };

export function ProductShareLink({
  path,
  productId,
  variantId,
}: {
  /** The server-resolved localized Product route. */
  path: string;
  productId: string;
  /** Only an exact match against current Product owner data may be passed. */
  variantId?: string;
}) {
  const t = useTranslations("Product");
  const fieldId = useId();
  const inputRef = useRef<HTMLInputElement>(null);
  const current = useRef(false);
  // The parent keys this control by route/Product/SKU. A permission prompt from
  // an earlier key can finish, but cannot present a stale result or move focus.
  useLayoutEffect(() => {
    current.current = true;
    return () => { current.current = false; };
  }, []);
  const [pending, setPending] = useState(false);
  const [result, setResult] = useState<ShareResult | null>(null);

  useEffect(() => {
    if (result?.status !== "manual") return;
    inputRef.current?.focus();
    inputRef.current?.select();
  }, [result]);

  async function copyLink() {
    let url: string;
    try {
      url = productShareUrl(window.location.origin, path, productId, variantId);
    } catch {
      setResult({ status: "unavailable" });
      return;
    }

    setPending(true);
    try {
      await navigator.clipboard.writeText(url);
      if (current.current) setResult({ status: "copied" });
    } catch {
      if (current.current) setResult({ status: "manual", url });
    } finally {
      if (current.current) setPending(false);
    }
  }

  return (
    <div className="space-y-2">
      <Button type="button" variant="outline" size="sm" disabled={pending} onClick={() => void copyLink()}>
        <Copy aria-hidden="true" />
        {t("shareCopy")}
      </Button>
      <div role="status" aria-live="polite" className="text-sm text-muted-foreground">
        {result?.status === "copied" && t("shareCopied")}
        {result?.status === "manual" && t("shareManual")}
        {result?.status === "unavailable" && t("shareUnavailable")}
      </div>
      {result?.status === "manual" && (
        <div className="max-w-lg space-y-1.5">
          <Label htmlFor={fieldId}>{t("shareLabel")}</Label>
          <Input id={fieldId} type="url" ref={inputRef} value={result.url} readOnly />
        </div>
      )}
    </div>
  );
}
