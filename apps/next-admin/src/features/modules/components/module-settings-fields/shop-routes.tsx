'use client';

import { useId, useState } from 'react';
import { useTranslations } from '@rustok/next-fluent/client';
import { isLosslessNumber } from 'lossless-json';
import { Input } from '@/shared/ui/shadcn/input';
import { Label } from '@/shared/ui/shadcn/label';
import type { EnabledSiteLanguage } from '@/shared/api/site-languages-api';
import {
  mergeSettingsJson,
  parseSettingsObject
} from '../module-settings-json';

export const SHOP_URLS_SETTING = 'storefront_shop_urls';

function editablePath(value: string): boolean {
  const segment = value.trim().replace(/^\//, '');
  return (
    !value.trim() ||
    (segment.length <= 63 && /^[a-z0-9]+(?:-[a-z0-9]+)*$/i.test(segment))
  );
}

export function CommerceShopRoutesFields({
  settingsText,
  onSettingsTextChange,
  onFieldValidityChange,
  disabled,
  languages
}: {
  settingsText: string;
  onSettingsTextChange: (value: string) => void;
  onFieldValidityChange: (field: string, valid: boolean) => void;
  disabled: boolean;
  languages: readonly EnabledSiteLanguage[];
}) {
  const t = useTranslations('modules');
  let settings: Record<string, unknown> | null = null;
  try {
    settings = parseSettingsObject(settingsText);
  } catch {
    /* The JSON editor remains available. */
  }
  const stored = settings?.[SHOP_URLS_SETTING];
  const paths =
    stored &&
    typeof stored === 'object' &&
    !Array.isArray(stored) &&
    !isLosslessNumber(stored)
      ? (stored as Record<string, unknown>)
      : {};

  return (
    <fieldset
      className='min-w-0 space-y-3'
      disabled={disabled || settings === null}
    >
      <legend className='text-sm font-medium'>
        {t('settings.shopUrls.title')}
      </legend>
      <p className='text-muted-foreground text-xs'>
        {t('settings.shopUrls.help')}
      </p>
      {languages.map((language) => (
        <ShopLocalePath
          key={language.locale}
          language={language}
          value={
            typeof paths[language.locale] === 'string'
              ? (paths[language.locale] as string)
              : ''
          }
          onValidityChange={(valid) =>
            onFieldValidityChange(
              SHOP_URLS_SETTING + '.' + language.locale,
              valid
            )
          }
          onChange={(value) => {
            const next = { ...paths };
            if (value) {
              Object.defineProperty(next, language.locale, {
                value,
                enumerable: true,
                configurable: true,
                writable: true
              });
            } else {
              delete next[language.locale];
            }
            onSettingsTextChange(
              mergeSettingsJson(settingsText, { [SHOP_URLS_SETTING]: next })
            );
          }}
        />
      ))}
    </fieldset>
  );
}

function ShopLocalePath({
  language,
  value,
  onValidityChange,
  onChange
}: {
  language: EnabledSiteLanguage;
  value: string;
  onValidityChange: (valid: boolean) => void;
  onChange: (value: string) => void;
}) {
  const t = useTranslations('modules');
  const id = useId();
  const [invalidDraft, setInvalidDraft] = useState<string | null>(null);
  return (
    <div className='space-y-1'>
      <Label htmlFor={id}>
        {language.nativeName || language.name} ({language.locale})
      </Label>
      <Input
        id={id}
        value={invalidDraft ?? value}
        placeholder='/shop'
        autoCapitalize='none'
        spellCheck={false}
        aria-invalid={invalidDraft !== null}
        aria-describedby={invalidDraft !== null ? id + '-error' : undefined}
        onChange={(event) => {
          const next = event.currentTarget.value;
          const valid = editablePath(next);
          setInvalidDraft(valid ? null : next);
          onValidityChange(valid);
          if (valid) onChange(next.trim());
        }}
      />
      {invalidDraft !== null && (
        <p id={id + '-error'} className='text-destructive text-xs'>
          {t('settings.shopUrls.invalid')}
        </p>
      )}
    </div>
  );
}
