import { useTheme } from 'next-themes';
import { useTranslations } from '@rustok/next-fluent/client';
import { useMemo } from 'react';
import type { PaletteAction } from './model';

export default function useThemeSwitching(): PaletteAction[] {
  const { resolvedTheme, setTheme } = useTheme();
  const t = useTranslations('app.command');

  return useMemo(
    () => [
      {
        id: 'toggleTheme',
        name: t('toggleTheme'),
        shortcut: ['t', 't'],
        section: t('theme'),
        perform: () => setTheme(resolvedTheme === 'dark' ? 'light' : 'dark')
      },
      {
        id: 'setLightTheme',
        name: t('setLightTheme'),
        section: t('theme'),
        perform: () => setTheme('light')
      },
      {
        id: 'setDarkTheme',
        name: t('setDarkTheme'),
        section: t('theme'),
        perform: () => setTheme('dark')
      }
    ],
    [resolvedTheme, setTheme, t]
  );
}
