import assert from 'node:assert/strict';
import test from 'node:test';

import {
  acceptedLanguageRanges,
  MAX_ACCEPT_LANGUAGE_LEN,
  parseAcceptLanguage
} from './accept-language.ts';

test('malformed field bytes are not normalized into valid preferences', () => {
  const header =
    'fr\r\n, de;ignored=\0, \u00a0es, ja;q=1\x7f, \ten;q=0.8\t, ru;q=0.7';
  assert.deepEqual(parseAcceptLanguage(header), [
    { range: 'en', qualityThousandths: 800 },
    { range: 'ru', qualityThousandths: 700 }
  ]);
});

test('the field limit counts UTF-8 bytes before ignoring malformed ranges', () => {
  const suffix = 'é'.repeat(2047);
  assert.equal(
    new TextEncoder().encode('en,' + suffix).byteLength,
    MAX_ACCEPT_LANGUAGE_LEN + 1
  );
  assert.deepEqual(acceptedLanguageRanges('en,' + suffix), []);
  assert.deepEqual(acceptedLanguageRanges('en,' + suffix.slice(1)), ['en']);
});

test('oversized locale ranges are skipped independently', () => {
  const locale = 'en-' + 'abcde-'.repeat(10) + 'fghij';
  assert.ok(locale.length > 64);
  assert.deepEqual(acceptedLanguageRanges(locale + ',ru;q=0.5'), ['ru']);
});

test('canonical complete ranges preserve extensions and deduplicate aliases', () => {
  assert.deepEqual(
    acceptedLanguageRanges(
      'iw_IL-u-ca-hebrew;q=0.8, HE-il-u-ca-hebrew;q=0.9, ru-u;q=1, en--US, en;q=0.5'
    ),
    ['he-IL-u-ca-hebrew', 'en']
  );
});

test('proxy and request config share quality-ranked host precedence', async () => {
  const { resolveEffectiveLocale, matchSupportedLocale } =
    await import('./config.ts');
  assert.equal(
    resolveEffectiveLocale({ acceptLanguage: 'en;q=0.1, ru;q=0.9' }),
    'ru'
  );
  assert.equal(
    resolveEffectiveLocale({ acceptLanguage: 'en;q=0, ru;q=0.5' }),
    'ru'
  );
  assert.equal(
    resolveEffectiveLocale({ query: 'en-u', cookie: 'ru_RU' }),
    'ru'
  );
  assert.equal(
    resolveEffectiveLocale({ query: 'en', cookie: 'ru', acceptLanguage: 'ru' }),
    'en'
  );
  assert.equal(
    resolveEffectiveLocale({
      cookie: 'invalid!',
      effectiveHeader: 'ru',
      acceptLanguage: 'en'
    }),
    'ru'
  );
  assert.equal(
    resolveEffectiveLocale({
      effectiveHeader: 'ru-u',
      acceptLanguage: 'ru;q=0.8'
    }),
    'ru'
  );
  assert.equal(resolveEffectiveLocale({ acceptLanguage: 'fr, *;q=0.5' }), 'en');
  assert.equal(matchSupportedLocale('ru-u-ca-gregory'), 'ru');
  assert.equal(matchSupportedLocale('ru-!'), undefined);
  assert.equal(matchSupportedLocale('ru' + ' '.repeat(63)), undefined);
});

test('malformed parameter names do not grant implicit maximum quality', () => {
  const header =
    'de;q 0, fr;q:0, es;q 0=1, it;=0, ja;, nl;Q, pt;q=0;q=1, ru;extra=value;q=0.7, en;flag;Q = 0.8';
  assert.deepEqual(parseAcceptLanguage(header), [
    { range: 'en', qualityThousandths: 800 },
    { range: 'ru', qualityThousandths: 700 }
  ]);
  assert.deepEqual(acceptedLanguageRanges(header), ['en', 'ru']);
});
