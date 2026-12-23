"use client";

import { createContext, useContext } from "react";

// A host supplies only DOM placement targets, never Forum data or credentials.
export type ForumLayoutTargets = {
  categories?: HTMLDivElement;
  topics?: HTMLDivElement;
  opening?: HTMLDivElement;
  replies?: HTMLDivElement;
  outline?: HTMLDivElement;
  tags?: HTMLDivElement;
  composer?: HTMLDivElement;
  breadcrumbs?: HTMLDivElement;
  actions?: HTMLDivElement;
  newTopic?: HTMLDivElement;
  listingHeader?: HTMLDivElement;
  feedFilters?: HTMLDivElement;
  relatedTopics?: HTMLDivElement;
};

export const ForumLayoutSlots = createContext<ForumLayoutTargets>({});
export const useForumLayoutSlots = () => useContext(ForumLayoutSlots);

// Geometry invalidation is separate from the target map: identical block sets
// can occupy different DOM nodes after a published layout revision.
export const ForumLayoutRevision = createContext<string | null>(null);
export const useForumLayoutRevision = () => useContext(ForumLayoutRevision);
