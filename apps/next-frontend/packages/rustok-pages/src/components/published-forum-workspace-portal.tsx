"use client";

import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";

// Keep the marker selector independent of the server-only HTML parser.
const selector = 'div[data-rustok-forum-workspace="v1"]';

export function PublishedForumWorkspacePortal({ children }: { children: ReactNode }) {
  const anchor = useRef<HTMLSpanElement>(null);
  const [target, setTarget] = useState<HTMLDivElement | null>(null);
  useLayoutEffect(() => {
    const body = anchor.current?.previousElementSibling;
    if (!(body instanceof HTMLDivElement) || !body.matches('.fly-page-body[data-fly-page-body="true"]')) return;
    for (const slot of body.querySelectorAll(selector)) {
      if (!(slot instanceof HTMLDivElement) || slot.closest("[data-fly-page-body]") !== body ||
          body.contains(slot.closest("[data-rustok-page-builder-storefront]")) ||
          slot.children.length || slot.textContent?.trim()) continue;
      setTarget(slot);
      break;
    }
  }, []);
  // SSR and an invalid browser slot retain the same authorized workspace below the artifact.
  return <>
    <span ref={anchor} hidden aria-hidden="true" />
    {target ? createPortal(children, target) : <div>{children}</div>}
  </>;
}
