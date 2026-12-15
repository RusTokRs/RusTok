/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

function csvField(value: string): string {
  const text = /^[\t\r\n]/.test(value) || /^[=+@-]/.test(value.trimStart())
    ? `'${value}`
    : value;
  return `"${text.replaceAll('"', '""')}"`;
}

/** Encode only the fields the caller has authorized and projected for export. */
export function encodeCsv(headers: readonly string[], rows: Iterable<readonly string[]>): string {
  if (!headers.length) return '';
  const records = [headers.map(csvField).join(',')];
  for (const row of rows) {
    if (row.length !== headers.length) {
      throw new RangeError('CSV row length must match the header');
    }
    records.push(row.map(csvField).join(','));
  }
  return `${records.join('\r\n')}\r\n`;
}
