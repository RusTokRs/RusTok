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

import { useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { Button } from "@/shared/ui/base/button";

type Section = { id: string; title: string; content: ReactNode };
type TabIndex = 0 | 1;
type TabsState = { active: TabIndex; reveal?: string };

const tabId = (section: Section) => section.id + "-tab";

export function ProductDetailSections({
  description,
  specifications,
  label,
}: {
  description?: Section;
  specifications?: Section;
  label: string;
}) {
  if (description && specifications) {
    return (
      <ProductSectionTabs
        key={description.id + ":" + specifications.id}
        description={description}
        specifications={specifications}
        label={label}
      />
    );
  }
  const section = description ?? specifications;
  return section ? (
    <section id={section.id} className="scroll-mt-24 space-y-3">
      <h2 className="text-lg font-semibold text-foreground">{section.title}</h2>
      {section.content}
    </section>
  ) : null;
}

function ProductSectionTabs({ description, specifications, label }: {
  description: Section;
  specifications: Section;
  label: string;
}) {
  const [tabs, setTabs] = useState<TabsState | null>(null);
  const descriptionTab = useRef<HTMLAnchorElement>(null);
  const specificationsTab = useRef<HTMLAnchorElement>(null);
  const sections = [description, specifications] as const;

  useLayoutEffect(() => {
    function readFragment(): TabsState | null {
      let id: string;
      try {
        id = decodeURIComponent(window.location.hash.slice(1));
      } catch {
        return null;
      }
      if (id === description.id) return { active: 0, reveal: id };
      if (id === specifications.id) return { active: 1, reveal: id };
      return null;
    }
    function onHashChange() {
      const match = readFragment();
      if (match) setTabs(match);
    }
    // Keep both nodes and real link navigation for SSR. The browser can only
    // know the fragment after hydration; establish the active panel before paint.
    setTabs(readFragment() ?? { active: document.activeElement === specificationsTab.current ? 1 : 0 });
    window.addEventListener("hashchange", onHashChange);
    return () => window.removeEventListener("hashchange", onHashChange);
  }, [description.id, specifications.id]);

  useLayoutEffect(() => {
    if (tabs?.reveal) {
      // A browser cannot scroll to a hidden panel before its matching hash event.
      document.getElementById(tabs.reveal)?.scrollIntoView({ block: "start", behavior: "instant" });
    }
  }, [tabs]);

  function focusTab(event: KeyboardEvent<HTMLAnchorElement>, current: TabIndex) {
    if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    let next: TabIndex;
    if (event.key === " ") {
      event.preventDefault();
      setTabs({ active: current });
      return;
    }
    if (event.key === "Home") next = 0;
    else if (event.key === "End") next = 1;
    else if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
      const rtl = window.getComputedStyle(event.currentTarget).direction === "rtl";
      const step = (event.key === "ArrowRight" ? 1 : -1) * (rtl ? -1 : 1);
      next = ((current + step + sections.length) % sections.length) as TabIndex;
    } else return;
    event.preventDefault();
    // The panels are already loaded, so keyboard focus activates immediately.
    setTabs({ active: next });
    (next === 0 ? descriptionTab : specificationsTab).current?.focus();
  }

  const groupClass = "inline-flex max-w-full flex-wrap items-center gap-1 rounded-lg bg-muted p-1 text-muted-foreground";
  return (
    <div className="space-y-6">
      <div role={tabs ? "tablist" : "navigation"} aria-label={label} className={groupClass}>
        {sections.map((section, index) => {
          const tab = index as TabIndex;
          return (
            <Button
              key={section.id}
              asChild
              size="sm"
              variant="ghost"
              className="min-w-0 max-w-full whitespace-normal aria-selected:bg-background aria-selected:font-semibold aria-selected:text-foreground aria-selected:shadow-xs"
            >
              <a
                ref={tab === 0 ? descriptionTab : specificationsTab}
                id={tabId(section)}
                href={"#" + section.id}
                role={tabs ? "tab" : undefined}
                aria-controls={tabs ? section.id : undefined}
                aria-selected={tabs ? tabs.active === tab : undefined}
                tabIndex={tabs ? (tabs.active === tab ? 0 : -1) : undefined}
                onClick={tabs ? (event) => {
                  if (event.button !== 0 || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
                  event.preventDefault();
                  setTabs({ active: tab });
                } : undefined}
                onKeyDown={tabs ? (event) => focusTab(event, tab) : undefined}
              >
                {section.title}
              </a>
            </Button>
          );
        })}
      </div>
      {sections.map((section, index) => (
        <section
          key={section.id}
          id={section.id}
          role={tabs ? "tabpanel" : undefined}
          aria-labelledby={tabs ? tabId(section) : undefined}
          hidden={tabs ? tabs.active !== index : undefined}
          tabIndex={tabs && tabs.active === index ? 0 : undefined}
          className="scroll-mt-24 space-y-3 rounded focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
        >
          <h2 className="text-lg font-semibold text-foreground">{section.title}</h2>
          {section.content}
        </section>
      ))}
    </div>
  );
}
