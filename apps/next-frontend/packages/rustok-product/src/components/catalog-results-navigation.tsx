/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

"use client";

import { createContext, type ComponentProps, type ReactNode, useContext, useEffect, useRef } from "react";
import Link from "@/shared/locale/shopper-navigation";

const resultsId = "product-results";
const resultsHash = `#${resultsId}`;
const FocusCatalogResults = createContext<((href: string) => void) | null>(null);

function queryKey(url: URL): string {
  url.searchParams.sort();
  return url.searchParams.toString();
}

export function CatalogResultsNavigation({ resultsHref, label, children }: {
  resultsHref: string;
  label: string;
  children: ReactNode;
}) {
  const region = useRef<HTMLElement>(null);
  const intent = useRef<{ source: string; pathname: string; href: string; query: string } | null>(null);

  useEffect(() => {
    const pending = intent.current;
    if (!pending) return;
    const location = new URL(window.location.href);
    if (location.href === pending.source) return;
    intent.current = null;

    if (resultsHref === pending.href && location.pathname === pending.pathname &&
        location.hash === resultsHash && queryKey(location) === pending.query) {
      // Next 16.4 scrolls to a fragment but leaves keyboard focus untouched.
      region.current?.focus({ preventScroll: true });
    }
  }, [resultsHref]);

  useEffect(() => {
    function cancel() { intent.current = null; }
    window.addEventListener("popstate", cancel);
    return () => window.removeEventListener("popstate", cancel);
  }, []);

  return (
    <FocusCatalogResults.Provider value={(href) => {
      const source = window.location.href;
      intent.current = {
        source,
        pathname: window.location.pathname,
        href,
        query: queryKey(new URL(href, source)),
      };
    }}>
      <section
        ref={region}
        id={resultsId}
        tabIndex={-1}
        aria-label={label}
        className="min-w-0 scroll-mt-24 space-y-4 rounded-sm focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-ring"
      >
        {children}
      </section>
    </FocusCatalogResults.Provider>
  );
}

/** Keep a real fragment link for direct/native navigation and add focus only for a Next pager click. */
export function CatalogPageLink({ href, ...props }: Omit<ComponentProps<typeof Link>, "href" | "onNavigate"> & { href: string }) {
  const focusResults = useContext(FocusCatalogResults);
  return <Link {...props} href={href + resultsHash} onNavigate={() => focusResults?.(href)} />;
}
