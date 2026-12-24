"use client";

import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { registerLandingOwnerSurfaces } from "./landing-bridge";
import { BLOG_EDITORIAL_ATTRIBUTE, isBlogEditorialSlot, type BlogEditorialContent, type BlogEditorialSlot } from "./blog-editorial-slots";

type Targets = Partial<Record<BlogEditorialSlot, HTMLDivElement>>;

function findTargets(body: HTMLDivElement): Targets {
  const result: Targets = {};
  for (const element of body.querySelectorAll(`div[${BLOG_EDITORIAL_ATTRIBUTE}]`)) {
    if (!(element instanceof HTMLDivElement) || element.closest("[data-fly-page-body]") !== body ||
        body.contains(element.closest("[data-rustok-page-builder-storefront]")) ||
        element.children.length || element.textContent?.trim()) continue;
    const slot = element.getAttribute(BLOG_EDITORIAL_ATTRIBUTE);
    if (isBlogEditorialSlot(slot)) result[slot] ??= element;
  }
  return result;
}

export function PublishedBlogEditorialPortal({ sections }: { sections: BlogEditorialContent }) {
  const anchor = useRef<HTMLSpanElement>(null);
  const [targets, setTargets] = useState<Targets>({});
  useEffect(() => {
    const body = anchor.current?.previousElementSibling;
    if (!(body instanceof HTMLDivElement) || !body.matches('.fly-page-body[data-fly-page-body="true"]')) return;
    let releaseOwnerSurfaces: (() => void) | undefined;
    const frame = window.requestAnimationFrame(() => {
      if (anchor.current?.previousElementSibling === body && body.isConnected) {
        const admitted = findTargets(body);
        releaseOwnerSurfaces = registerLandingOwnerSurfaces(Object.values(admitted));
        setTargets(admitted);
      }
    });
    return () => {
      window.cancelAnimationFrame(frame);
      releaseOwnerSurfaces?.();
    };
  }, []);
  return (
    <>
      <span ref={anchor} hidden aria-hidden="true" />
      {Object.entries(sections).map(([slot, content]) => {
        const target = isBlogEditorialSlot(slot) ? targets[slot] : undefined;
        return target ? createPortal(content, target, slot) : null;
      })}
    </>
  );
}
