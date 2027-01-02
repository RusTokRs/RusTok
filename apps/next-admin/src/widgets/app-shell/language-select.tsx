'use client';

import {
  LOCALE_COOKIE,
  localeLabels,
  locales,
  type Locale
} from '@/i18n/config';
import { NativeSelect } from '@rustok/ui-controls';
import { IconLanguage } from '@tabler/icons-react';
import { useLocale, useTranslations } from '@rustok/next-fluent/client';
import { usePathname, useRouter, useSearchParams } from 'next/navigation';

const COOKIE_MAX_AGE_SECONDS = 60 * 60 * 24 * 365;

function isLocale(value: string): value is Locale {
  return locales.includes(value as Locale);
}

function persistLocale(locale: Locale) {
  document.cookie = `${LOCALE_COOKIE}=${locale}; Path=/; Max-Age=${COOKIE_MAX_AGE_SECONDS}; SameSite=Lax`;
}

export function LanguageSelect() {
  const router = useRouter();
  const pathname = usePathname();
  const searchParams = useSearchParams();
  const currentLocale = useLocale();
  const t = useTranslations('app.nav');
  const value = isLocale(currentLocale) ? currentLocale : 'en';

  const handleLocaleChange = (nextLocale: string) => {
    if (!isLocale(nextLocale) || nextLocale === value) return;

    persistLocale(nextLocale);

    const params = new URLSearchParams(searchParams.toString());
    params.delete('locale');
    const query = params.toString();

    router.replace(query ? `${pathname}?${query}` : pathname, {
      scroll: false
    });
    router.refresh();
  };

  return (
    <div className='relative'>
      <IconLanguage
        aria-hidden='true'
        className='text-muted-foreground pointer-events-none absolute start-3 top-1/2 size-4 -translate-y-1/2'
      />
      <NativeSelect
        value={value}
        onChange={(event) => handleLocaleChange(event.currentTarget.value)}
        aria-label={t('language')}
        className='h-8 min-w-32 ps-9 pe-3'
      >
        {locales.map((locale) => (
          <option key={locale} value={locale}>
            {localeLabels[locale]}
          </option>
        ))}
      </NativeSelect>
    </div>
  );
}
