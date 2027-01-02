'use client';

import { getNavLabel, navItems } from '@/shared/config/nav-config';
import { useTranslations } from '@rustok/next-fluent/client';
import { useRouter } from 'next/navigation';
import {
  createContext,
  useContext,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode
} from 'react';
import { IconSearch, IconX } from '@tabler/icons-react';
import { Button } from '@/shared/ui/shadcn/button';
import useAdminGlobalSearchActions from './admin-global-search';
import useThemeSwitching from './use-theme-switching';
import { useFilteredNavItems } from '@/shared/hooks/use-nav';
import type { NavItem } from '@/shared/types';
import {
  advanceShortcut,
  groupCommands,
  matchCommands,
  type PaletteAction
} from './model';

const PaletteContext = createContext<{
  openPalette: () => void;
  open: boolean;
  dialogId: string;
} | null>(null);

export function SearchInput() {
  const palette = useContext(PaletteContext);
  const t = useTranslations('app.command');
  if (!palette) throw new Error('Command palette provider is missing');
  return (
    <Button
      variant='outline'
      className='bg-background text-muted-foreground relative h-9 w-full justify-start rounded-[0.5rem] text-sm font-normal shadow-none sm:pr-12 md:w-40 lg:w-64'
      onClick={palette.openPalette}
      aria-haspopup='dialog'
      aria-expanded={palette.open}
      aria-controls={palette.dialogId}
    >
      <IconSearch className='mr-2 h-4 w-4' />
      {t('trigger')}
      <kbd
        className='bg-muted pointer-events-none absolute top-[0.3rem] right-[0.3rem] hidden h-6 items-center gap-1 rounded border px-1.5 font-mono text-[10px] font-medium select-none sm:flex'
        aria-hidden='true'
      >
        ⌘K
      </kbd>
    </Button>
  );
}

export function CommandPalette({ children }: { children: ReactNode }) {
  const router = useRouter();
  const filteredItems = useFilteredNavItems(navItems);
  const tNav = useTranslations('app.nav');
  const t = useTranslations('app.command');
  const themeActions = useThemeSwitching();
  const [open, setOpen] = useState(false);
  const [generation, setGeneration] = useState(0);
  const [query, setQuery] = useState('');
  const [activeId, setActiveId] = useState<string | null>(null);
  const dialog = useRef<HTMLDialogElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const dialogId = useId();
  const listId = useId();
  const ownerActions = useAdminGlobalSearchActions(query, open, generation);

  const navigation = useMemo(() => {
    const collect = (items: NavItem[], section: string): PaletteAction[] =>
      items.flatMap((item) => {
        const label = getNavLabel(tNav, item);
        const actions: PaletteAction[] =
          item.url !== '#'
            ? [
                {
                  id: `${item.url}-${item.title}-action`,
                  name: label,
                  shortcut: item.shortcut,
                  keywords: `${item.title} ${label}`,
                  section,
                  subtitle: `${t('goTo')} ${label}`,
                  perform: () => router.push(item.url)
                }
              ]
            : [];
        return [...actions, ...collect(item.items ?? [], label)];
      });
    return collect(filteredItems, t('navigation'));
  }, [filteredItems, router, t, tNav]);

  const commands = useMemo(
    () => [...navigation, ...themeActions],
    [navigation, themeActions]
  );
  const localMatches = useMemo(
    () => (open ? matchCommands(commands, query) : []),
    [open, commands, query]
  );
  const groups = groupCommands([...localMatches, ...ownerActions]);
  const results = groups.flatMap(([, actions]) => actions);
  const activeIndex = Math.max(
    0,
    results.findIndex((action) => action.id === activeId)
  );
  const active = results[activeIndex];
  const optionId = (index: number) => `${listId}-${index}`;

  function openPalette() {
    if (!dialog.current || dialog.current.open) return;
    setQuery('');
    setActiveId(null);
    setGeneration((value) => value + 1);
    dialog.current.showModal();
    input.current?.focus();
    setOpen(true);
  }

  function closePalette() {
    dialog.current?.close();
    setOpen(false);
    setQuery('');
    setActiveId(null);
  }

  useEffect(() => {
    let pending: string[] = [];
    let pressedAt = 0;
    function handleShortcut(event: globalThis.KeyboardEvent) {
      if (event.defaultPrevented || event.isComposing || event.repeat) return;
      if (
        (event.metaKey || event.ctrlKey) &&
        !event.altKey &&
        !event.shiftKey &&
        event.key.toLowerCase() === 'k'
      ) {
        event.preventDefault();
        if (dialog.current?.open) closePalette();
        else openPalette();
        pending = [];
        return;
      }
      if (
        dialog.current?.open ||
        event.metaKey ||
        event.ctrlKey ||
        event.altKey ||
        event.shiftKey ||
        (event.target instanceof HTMLElement &&
          (event.target.isContentEditable ||
            !!event.target.closest(
              'input, textarea, select, button, [role="textbox"], dialog'
            )))
      ) {
        pending = [];
        return;
      }
      const now = performance.now();
      const next = advanceShortcut(
        commands,
        now - pressedAt <= 400 ? pending : [],
        event.key.toLowerCase()
      );
      pressedAt = now;
      pending = next.pending;
      if (next.action) {
        event.preventDefault();
        next.action.perform();
      }
    }
    window.addEventListener('keydown', handleShortcut);
    return () => window.removeEventListener('keydown', handleShortcut);
  }, [commands]);

  const activeActionId = active?.id;
  useEffect(() => {
    if (open && activeActionId)
      document
        .getElementById(`${listId}-${activeIndex}`)
        ?.scrollIntoView({ block: 'nearest' });
  }, [open, activeActionId, activeIndex, listId]);

  function execute(action: PaletteAction) {
    closePalette();
    action.perform();
  }

  function handleInputKey(event: KeyboardEvent<HTMLInputElement>) {
    if (event.nativeEvent.isComposing) return;
    const direction =
      event.key === 'ArrowDown' || (event.ctrlKey && event.key === 'n')
        ? 1
        : event.key === 'ArrowUp' || (event.ctrlKey && event.key === 'p')
          ? -1
          : 0;
    if (direction) {
      event.preventDefault();
      const next =
        results[
          Math.min(results.length - 1, Math.max(0, activeIndex + direction))
        ];
      if (next) setActiveId(next.id);
    } else if (event.key === 'Enter' && active) {
      event.preventDefault();
      execute(active);
    }
  }

  return (
    <PaletteContext.Provider value={{ openPalette, open, dialogId }}>
      {children}
      <dialog
        ref={dialog}
        id={dialogId}
        aria-label={t('title')}
        data-slot='command-palette'
        className='bg-card text-card-foreground backdrop:bg-background/80 m-auto max-h-[calc(100dvh_-_2rem)] w-[calc(100%_-_2rem)] max-w-[600px] overflow-auto rounded-lg border p-0 shadow-lg backdrop:backdrop-blur-sm'
        onCancel={(event) => {
          event.preventDefault();
          closePalette();
        }}
        onClick={(event) => {
          if (event.target === event.currentTarget) closePalette();
        }}
      >
        <div>
          <div className='bg-card border-border sticky top-0 z-10 flex items-center border-b'>
            <input
              ref={input}
              role='combobox'
              aria-label={t('placeholder')}
              aria-autocomplete='list'
              aria-expanded={open}
              aria-controls={listId}
              aria-activedescendant={active ? optionId(activeIndex) : undefined}
              autoComplete='off'
              spellCheck={false}
              value={query}
              placeholder={t('placeholder')}
              onChange={(event) => {
                setQuery(event.target.value);
                setActiveId(null);
              }}
              onKeyDown={handleInputKey}
              className='bg-card min-w-0 flex-1 border-none px-6 py-4 text-lg outline-hidden'
            />
            <Button
              variant='ghost'
              size='icon'
              className='mr-2 shrink-0'
              type='button'
              aria-label={t('close')}
              onClick={closePalette}
            >
              <IconX aria-hidden='true' />
            </Button>
          </div>
          <div
            id={listId}
            role='listbox'
            aria-label={t('results')}
            className='max-h-[400px] overflow-auto overscroll-contain'
          >
            {groups.map(([section, actions]) => (
              <div role='group' aria-label={section} key={section}>
                <div
                  aria-hidden='true'
                  className='text-muted-foreground px-4 py-2 text-xs uppercase'
                >
                  {section}
                </div>
                {actions.map((action) => {
                  const index = results.indexOf(action);
                  const selected = index === activeIndex;
                  return (
                    <div
                      key={action.id}
                      id={optionId(index)}
                      role='option'
                      aria-selected={selected}
                      onMouseMove={() => setActiveId(action.id)}
                      onMouseDown={(event) => event.preventDefault()}
                      onClick={() => execute(action)}
                      className={`flex cursor-pointer items-center justify-between gap-2 border-l-4 px-4 py-3 ${selected ? 'border-primary bg-accent/50' : 'border-transparent'}`}
                    >
                      <div className='flex min-w-0 flex-col'>
                        <span>{action.name}</span>
                        {action.subtitle && (
                          <span className='text-muted-foreground text-sm'>
                            {action.subtitle}
                          </span>
                        )}
                      </div>
                      {action.shortcut?.length ? (
                        <kbd className='bg-muted shrink-0 rounded border px-1.5 text-xs'>
                          {action.shortcut.join(' ')}
                        </kbd>
                      ) : null}
                    </div>
                  );
                })}
              </div>
            ))}
          </div>
          {!results.length && (
            <p
              role='status'
              className='text-muted-foreground px-6 py-4 text-sm'
            >
              {t('noResults')}
            </p>
          )}
        </div>
      </dialog>
    </PaletteContext.Provider>
  );
}
