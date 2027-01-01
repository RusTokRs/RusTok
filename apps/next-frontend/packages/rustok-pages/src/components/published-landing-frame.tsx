/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */
"use client";

import type { ReactNode } from "react";
import { useStorefrontPathname } from "@/shared/locale/shopper-navigation";
import {
  landingStylesheetHref,
  landingStylesheetScope,
  type LandingStylesheetRequest,
} from "./landing-stylesheet-reference";

/** Keep the frame stable across publication changes. A relative-resource
 * base and exact immutable publication identity scope every external sheet. */
export function PublishedLandingFrame({ stylesheet, className, children }: {
  stylesheet: LandingStylesheetRequest | null;
  className: string;
  children: ReactNode;
}) {
  const path = useStorefrontPathname();
  const href = stylesheet ? landingStylesheetHref(path, stylesheet) : null;
  const scope = stylesheet ? landingStylesheetScope(path, stylesheet) : undefined;
  return (
    <div className={`fly-page-container ${className}`} data-fly-landing-scope={scope}>
      {href ? <link key={href} rel="stylesheet" href={href} data-fly-landing-styles="true" /> : null}
      {children}
    </div>
  );
}
