import assert from 'node:assert/strict';
import test from 'node:test';

import {
  acceptedLanguageRanges,
  MAX_ACCEPT_LANGUAGE_LEN,
  parseAcceptLanguage
} from './accept-language.ts';

test('malformed field bytes are not normalized into valid preferences', () => {
  const header = 'fr\r\n, de;ignored=\0, \u00a0es, ja;q=1\x7f, \ten;q=0.8\t, ru;q=0.7';
  assert.deepEqual(parseAcceptLanguage(header), [
    { range: 'en', qualityThousandths: 800 },
    { range: 'ru', qualityThousandths: 700 }
  ]);
});

test('the field limit counts UTF-8 bytes before ignoring malformed ranges', () => {
  const suffix = 'é'.repeat(2047);
  assert.equal(new TextEncoder().encode('en,' + suffix).byteLength, MAX_ACCEPT_LANGUAGE_LEN + 1);
  assert.deepEqual(acceptedLanguageRanges('en,' + suffix), []);
  assert.deepEqual(acceptedLanguageRanges('en,' + suffix.slice(1)), ['en']);
});

test('oversized locale ranges are skipped independently', () => {
  const locale = 'en-' + 'abcde-'.repeat(10) + 'fghij';
  assert.ok(locale.length > 64);
  assert.deepEqual(acceptedLanguageRanges(locale + ',ru;q=0.5'), ['ru']);
});
