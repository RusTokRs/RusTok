import Fuse from 'fuse.js';

export type PaletteAction = {
  id: string;
  name: string;
  section: string;
  keywords?: string;
  subtitle?: string;
  shortcut?: string[];
  perform: () => void;
};

// Preserve the locked fuzzy matcher and its per-field weights independently
// of the old renderer. Owner-ranked remote results are not filtered again.
export function matchCommands(actions: PaletteAction[], query: string) {
  if (!query.trim()) return actions;
  const matcher = new Fuse(actions, {
    keys: [
      { name: 'name', weight: 0.5 },
      { name: 'keywords', weight: 0.3 },
      { name: 'subtitle', weight: 0.2 }
    ],
    ignoreLocation: true,
    ignoreDiacritics: true,
    threshold: 0.2,
    useTokenSearch: true,
    tokenMatch: 'all'
  });
  return matcher.search(query.trim()).map(({ item }) => item);
}

export function groupCommands(actions: PaletteAction[]) {
  const groups = new Map<string, PaletteAction[]>();
  for (const action of actions) {
    const group = groups.get(action.section);
    if (group) group.push(action);
    else groups.set(action.section, [action]);
  }
  return [...groups];
}

export function advanceShortcut(
  actions: PaletteAction[],
  previous: string[],
  key: string
): { action?: PaletteAction; pending: string[] } {
  const shortcuts = actions.filter((action) => action.shortcut?.length);
  for (const sequence of [[...previous, key], [key]]) {
    const matching = shortcuts.filter((action) =>
      sequence.every((part, index) => action.shortcut?.[index] === part)
    );
    const complete = matching.filter(
      (action) => action.shortcut?.length === sequence.length
    );
    // Ambiguous shortcuts cannot silently dispatch one of several commands.
    if (complete.length === 1) return { action: complete[0], pending: [] };
    if (complete.length > 1) return { pending: [] };
    if (matching.length) return { pending: sequence };
  }
  return { pending: [] };
}
