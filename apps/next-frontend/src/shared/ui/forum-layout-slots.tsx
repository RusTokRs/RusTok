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
};

export const ForumLayoutSlots = createContext<ForumLayoutTargets>({});
export const useForumLayoutSlots = () => useContext(ForumLayoutSlots);
