import type { ModuleSettingField } from '@/shared/api/modules';
import { isLosslessNumber, parse, stringify } from 'lossless-json';

/** Preserve every JSON number while displaying or submitting a settings document. */
export function formatSettingsJson(text: string, pretty: boolean): string {
  const result = stringify(parse(text), null, pretty ? 2 : undefined);
  if (result === undefined) throw new Error('Settings are not serializable');
  return result;
}

/** Parse the editor's object without converting its numbers to JavaScript numbers. */
export function parseSettingsObject(text: string): Record<string, unknown> {
  const value = parse(text);
  if (
    !value ||
    typeof value !== 'object' ||
    Array.isArray(value) ||
    isLosslessNumber(value)
  ) {
    throw new Error('Settings must be a JSON object');
  }
  return value as Record<string, unknown>;
}

/** Unsigned decimal JSON integer, retained as a lexical number, not a JS number. */
export function parseSettingsUnsignedInteger(text: string) {
  if (!/^(0|[1-9][0-9]*)$/.test(text)) {
    throw new Error('Expected an unsigned decimal integer');
  }
  return parse(text);
}

/** Update object fields without rounding unrelated numeric values. */
export function mergeSettingsJson(
  text: string,
  updates: Record<string, unknown>
): string {
  const value = parseSettingsObject(text);
  const result = stringify({ ...value, ...updates }, null, 2);
  if (result === undefined) throw new Error('Settings are not serializable');
  return result;
}

/** Show only declared string choices. Never replace an invalid explicit value with a default. */
export function settingsChoices(text: string, fields: ModuleSettingField[]) {
  let values: Record<string, unknown>;
  try {
    values = parseSettingsObject(text);
  } catch {
    // Keep the raw editor usable while the document is incomplete.
    return [];
  }
  return fields.flatMap(({ key, type, description, options, defaultValue }) => {
    if (
      type !== 'string' ||
      !options.length ||
      !options.every(
        (option): option is string =>
          typeof option === 'string' && option.length > 0
      )
    )
      return [];
    const raw = Object.hasOwn(values, key) ? values[key] : defaultValue;
    const value = typeof raw === 'string' && options.includes(raw) ? raw : '';
    return [{ key, description, options, value }];
  });
}

/** Hidden module fields are projected out of the editor, without rounding numbers. */
export function redactSettingsKeys(
  text: string,
  keys: readonly string[]
): string {
  if (keys.length === 0) return text;
  const object = parseSettingsObject(text);
  if (!keys.some((key) => Object.hasOwn(object, key))) return text;
  for (const key of keys) delete object[key];
  const result = stringify(object, null, 2);
  if (result === undefined) throw new Error('Settings are not serializable');
  return result;
}

/** Keep exact owner values (and absence), never a submitted value for a hidden field. */
export function submitSettingsJson(
  draft: string,
  snapshot: string,
  hiddenKeys: readonly string[]
): string {
  const document = parseSettingsObject(draft);
  if (hiddenKeys.length) {
    const original = parseSettingsObject(snapshot);
    for (const key of hiddenKeys) {
      if (Object.hasOwn(original, key)) {
        Object.defineProperty(document, key, {
          value: original[key],
          enumerable: true,
          configurable: true,
          writable: true
        });
      } else delete document[key];
    }
  }
  const result = stringify(document);
  if (result === undefined) throw new Error('Settings are not serializable');
  return result;
}

export function settingsStringInputs(
  text: string,
  fields: ModuleSettingField[],
  additionalKeys: readonly string[] = []
) {
  let values: Record<string, unknown>;
  try {
    values = parseSettingsObject(text);
  } catch {
    return [];
  }
  return fields.flatMap(
    ({ key, type, description, options, defaultValue, requiredModules }) => {
      if (
        type !== 'string' ||
        options.length ||
        (!requiredModules?.length && !additionalKeys.includes(key))
      )
        return [];
      const raw = Object.hasOwn(values, key) ? values[key] : defaultValue;
      return [{ key, description, value: typeof raw === 'string' ? raw : '' }];
    }
  );
}
