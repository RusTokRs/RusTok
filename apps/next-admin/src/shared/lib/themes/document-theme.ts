import { META_THEME_COLORS } from './theme.config';

/** Synchronize browser chrome with the actual next-themes class, never a
 * second preference store or a dynamic CSS declaration. */
export function bindDocumentTheme(doc: Document): () => void {
  const root = doc.documentElement;
  const win = doc.defaultView;
  if (!win) throw new Error('Theme binding requires a live document');

  let dark = root.classList.contains('dark');
  let frame = 0;
  const sync = () => {
    const meta = doc.querySelector('meta[name="theme-color"]');
    const color = META_THEME_COLORS[dark ? 'dark' : 'light'];
    if (meta && meta.getAttribute('content') !== color) {
      meta.setAttribute('content', color);
    }
  };
  sync();

  const observer = new win.MutationObserver(() => {
    const nextDark = root.classList.contains('dark');
    if (nextDark === dark) {
      sync();
      return;
    }
    dark = nextDark;
    root.classList.add('theme-switching');
    sync();
    win.cancelAnimationFrame(frame);
    // Suppress transitions through the first paint with the new theme.
    frame = win.requestAnimationFrame(() => {
      frame = win.requestAnimationFrame(() =>
        root.classList.remove('theme-switching')
      );
    });
  });
  observer.observe(root, { attributes: true, attributeFilter: ['class'] });
  // App Router metadata can be replaced during a client navigation.
  observer.observe(doc.head, {
    subtree: true,
    childList: true,
    attributes: true,
    attributeFilter: ['content']
  });

  return () => {
    observer.disconnect();
    win.cancelAnimationFrame(frame);
    root.classList.remove('theme-switching');
  };
}
