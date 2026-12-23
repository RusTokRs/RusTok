"use client";

import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { ForumLayoutSlots, type ForumLayoutTargets } from "@/shared/ui/forum-layout-slots";

type Targets = ForumLayoutTargets & { workspace?: HTMLDivElement };

export function PublishedForumWorkspacePortal({ children, allowParts = false, allowThreadParts = false }: {
  children: ReactNode;
  allowParts?: boolean;
  allowThreadParts?: boolean;
}) {
  const anchor = useRef<HTMLSpanElement>(null);
  const [targets, setTargets] = useState<Targets>({});
  useLayoutEffect(() => {
    const body = anchor.current?.previousElementSibling;
    if (!(body instanceof HTMLDivElement) || !body.matches('.fly-page-body[data-fly-page-body="true"]')) return;
    const next: Targets = {};
    for (const slot of body.querySelectorAll("div[data-rustok-forum-workspace]")) {
      if (!(slot instanceof HTMLDivElement) || slot.closest("[data-fly-page-body]") !== body ||
          body.contains(slot.closest("[data-rustok-page-builder-storefront]")) ||
          slot.children.length || slot.textContent?.trim()) continue;
      const marker = slot.getAttribute("data-rustok-forum-workspace");
      if (marker === "v1") next.workspace ??= slot;
      if (allowParts && marker === "categories-v1") next.categories ??= slot;
      if (allowParts && marker === "topics-v1") next.topics ??= slot;
      if (allowThreadParts && marker === "opening-v1") next.opening ??= slot;
      if (allowThreadParts && marker === "replies-v1") next.replies ??= slot;
      if (allowThreadParts && marker === "outline-v1") next.outline ??= slot;
      if (allowThreadParts && marker === "tags-v1") next.tags ??= slot;
      if (allowThreadParts && marker === "composer-v1") next.composer ??= slot;
      if (allowThreadParts && marker === "actions-v1") next.actions ??= slot;
      if ((allowParts || allowThreadParts) && marker === "breadcrumbs-v1") next.breadcrumbs ??= slot;
    }
    setTargets(next);
  }, [allowParts, allowThreadParts]);
  // A single route-owned Forum instance supplies all slots via its existing providers.
  return <>
    <span ref={anchor} hidden aria-hidden="true" />
    <ForumLayoutSlots.Provider value={targets}>
      {targets.workspace ? createPortal(children, targets.workspace) : <div>{children}</div>}
    </ForumLayoutSlots.Provider>
  </>;
}
