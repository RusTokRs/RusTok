"use client";

import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { ForumLayoutRevision, ForumLayoutSlots } from "@/shared/ui/forum-layout-slots";
import { registerLandingOwnerSurfaces } from "./landing-bridge";
import {
  resolveForumWorkspaceTargets, selectForumWorkspaceTargets, type ForumWorkspaceTargets,
} from "./forum-workspace-targets";

type Placement = { root: HTMLDivElement; targets: ForumWorkspaceTargets; revision: string };
type Admission = { body: HTMLDivElement; artifactKey: string; targets: ForumWorkspaceTargets };

export function PublishedForumWorkspacePortal({
  children, landing = null, artifactKey = null, allowPlacement = false,
  allowParts = false, allowThreadParts = false,
}: {
  children: ReactNode;
  landing?: ReactNode;
  artifactKey?: string | null;
  allowPlacement?: boolean;
  allowParts?: boolean;
  allowThreadParts?: boolean;
}) {
  const landingRef = useRef<HTMLDivElement>(null);
  const fallbackRef = useRef<HTMLDivElement>(null);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const admissionRef = useRef<Admission | null>(null);
  const [placement, setPlacement] = useState<Placement | null>(null);

  useLayoutEffect(() => {
    const fallback = fallbackRef.current;
    if (!fallback) return;
    const body = allowPlacement && artifactKey
      ? landingRef.current?.querySelector<HTMLDivElement>(
          ':scope > .fly-page-container > .fly-page-body[data-fly-page-body="true"]',
        )
      : null;
    let targets: ForumWorkspaceTargets = {};
    if (body && artifactKey) {
      let admission = admissionRef.current;
      if (!admission || admission.body !== body || admission.artifactKey !== artifactKey) {
        admission = {
          body, artifactKey,
          targets: resolveForumWorkspaceTargets(body, admission?.body === body ? admission.targets : {}),
        };
        admissionRef.current = admission;
      }
      targets = selectForumWorkspaceTargets(body, admission.targets, allowParts, allowThreadParts);
    } else {
      admissionRef.current = null;
    }

    // React keeps the same portal root after hydration even if the landing HTML
    // is replaced or no workspace marker survives. Moving the container does
    // not replace the provider tree or its active draft/read state.
    const root = rootRef.current ?? document.createElement("div");
    root.setAttribute("data-rustok-forum-live-workspace", "true");
    rootRef.current = root;
    const destination = targets.workspace ?? fallback;
    if (root.parentElement !== destination) destination.appendChild(root);
    const revision = JSON.stringify([artifactKey, allowPlacement, allowParts, allowThreadParts]);
    // Register both the complete workspace and independently placed live parts
    // before React mounts their controls inside the authored landing.
    const releaseOwnerSurfaces = registerLandingOwnerSurfaces(Object.values(targets));
    setPlacement({ root, targets, revision });
    return releaseOwnerSurfaces;
  }, [artifactKey, allowPlacement, allowParts, allowThreadParts]);

  useLayoutEffect(() => () => { rootRef.current?.remove(); }, []);

  return <div data-rustok-forum-layout-host="true" className="contents">
    <div ref={landingRef} className="contents">{landing}</div>
    <div ref={fallbackRef}>
      <ForumLayoutRevision.Provider value={placement?.revision ?? null}>
        <ForumLayoutSlots.Provider value={placement?.targets ?? {}}>
          {placement ? createPortal(children, placement.root) : children}
        </ForumLayoutSlots.Provider>
      </ForumLayoutRevision.Provider>
    </div>
  </div>;
}
