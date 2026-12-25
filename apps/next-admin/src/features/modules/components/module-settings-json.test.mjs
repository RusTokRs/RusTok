import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  formatSettingsJson,
  settingsChoices,
  mergeSettingsJson,
  parseSettingsObject,
  parseSettingsUnsignedInteger
} from './module-settings-json.ts';

test('settings submission retains the owner fixture nested integer boundaries', () => {
  const cases = parseSettingsObject(
    '{"cases":' +
      readFileSync(
        new URL(
          '../../../../../../crates/libs/rustok-settings/tests/fixtures/settings.json',
          import.meta.url
        ),
        'utf8'
      ) +
      '}'
  ).cases;
  const fixture = cases.find(({ normalized }) => normalized?.rules);
  const original = '{"rules":[{"limit":-9223372036854775808},{"limit":18446744073709551615}]}';
  const edited = mergeSettingsJson('{}', fixture.input);
  assert.equal(formatSettingsJson(edited, false), original);
  const overflow = cases.find(
    ({ input }) => input.limit?.toString() === '18446744073709551616'
  );
  assert.equal(
    formatSettingsJson(mergeSettingsJson('{}', overflow.input), false),
    '{"limit":18446744073709551616}'
  );
});

test('display, edit and submission preserve large nested numbers', () => {
  const text =
    '{"quota":9007199254740993,"nested":[18446744073709551615,1.2300],"enabled":false}';
  const formatted = formatSettingsJson(text, true);
  const edited = mergeSettingsJson(formatted, { enabled: true });
  assert.equal(
    formatSettingsJson(edited, false),
    '{"quota":9007199254740993,"nested":[18446744073709551615,1.2300],"enabled":true}'
  );
});

test('numeric field edits retain exact integer text, including zero', () => {
  const text = '{"limit":9007199254740993,"other":18446744073709551615}';
  assert.equal(parseSettingsObject(text).limit.toString(), '9007199254740993');
  const edited = mergeSettingsJson(text, {
    limit: parseSettingsUnsignedInteger('18446744073709551615')
  });
  assert.equal(
    formatSettingsJson(edited, false),
    '{"limit":18446744073709551615,"other":18446744073709551615}'
  );
  assert.equal(
    formatSettingsJson(
      mergeSettingsJson(text, { limit: parseSettingsUnsignedInteger('0') }),
      false
    ),
    '{"limit":0,"other":18446744073709551615}'
  );
  for (const invalid of ['', '-', '-1', '01', '1.5', '1e3', ' 1', 'NaN']) {
    assert.throws(() => parseSettingsUnsignedInteger(invalid));
  }
});

test('invalid and non-object settings cannot be silently merged', () => {
  for (const text of ['{', '[]', 'null', '9007199254740993']) {
    assert.throws(() => mergeSettingsJson(text, { enabled: true }));
  }
  assert.throws(() => formatSettingsJson('{"a":1,"a":2}', false));
});

test('owner choices preserve inheritance, explicit refusal and unrelated settings', () => {
  const field = {
    key: 'order_status',
    type: 'string',
    defaultValue: 'inherit',
    options: ['inherit', 'enabled', 'disabled']
  };
  const raw = '{"quota":9007199254740993}';
  assert.equal(settingsChoices(raw, [field])[0].value, 'inherit');
  const edited = mergeSettingsJson(raw, { order_status: 'disabled' });
  assert.equal(settingsChoices(edited, [field])[0].value, 'disabled');
  assert.equal(
    parseSettingsObject(edited).quota.toString(),
    '9007199254740993'
  );
  assert.equal(settingsChoices('{"order_status":null}', [field])[0].value, '');
  assert.deepEqual(settingsChoices('{', [field]), []);
  assert.deepEqual(settingsChoices(raw, [{ ...field, options: [false] }]), []);
  assert.deepEqual(settingsChoices(raw, []), []);
});

test('hidden dependencies are redacted and exact hidden values or absence restored on submission', async () => {
  const { redactSettingsKeys, submitSettingsJson } =
    await import('./module-settings-json.ts');
  const original = '{"shop":"saved","forum":9007199254740993,"visible":"old"}';
  const hidden = ['shop', 'forum', 'absent'];
  assert.deepEqual(JSON.parse(redactSettingsKeys(original, hidden)), {
    visible: 'old'
  });
  const draft =
    '{"shop":"manually entered","absent":"manually entered","visible":"new"}';
  assert.equal(
    submitSettingsJson(draft, original, hidden),
    '{"shop":"saved","visible":"new","forum":9007199254740993}'
  );
  assert.throws(() => submitSettingsJson('{"visible":"new"}', '{', hidden));
});
