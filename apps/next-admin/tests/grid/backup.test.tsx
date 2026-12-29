import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { FluentProvider } from '@rustok/next-fluent/client';
import { JSDOM } from 'jsdom';
import React from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { BackupTable } from '../../packages/backup/src/pages/backup-table';

test('Backup grid shows exact catalog metadata and localized empty state', () => {
  const messages = readFileSync(
    new URL('../../messages/ru.ftl', import.meta.url),
    'utf8'
  );
  const row = {
    archiveSha256: 'b'.repeat(64),
    archiveBytes: '9007199254740993',
    registeredAt: '2026-12-27T00:00:00.000000Z',
    formatVersion: 3,
    postgresMajor: 16,
    moduleCount: 70,
    objectCount: 0
  };
  const render = (records: (typeof row)[]) =>
    new JSDOM(
      renderToStaticMarkup(
        <FluentProvider locale='ru' messages={messages}>
          <BackupTable records={records} onReview={() => {}} />
        </FluentProvider>
      )
    ).window.document;
  const doc = render([row]);
  assert.equal(doc.querySelectorAll('tbody tr').length, 1);
  assert.match(doc.body.textContent ?? '', /Резервные|SHA-256/);
  assert.match(doc.body.textContent ?? '', /9007199254740993/);
  assert.match(doc.body.textContent ?? '', /2026-12-27T00:00:00\.000000Z/);
  assert.match(doc.body.textContent ?? '', /Модули/);
  assert.equal(doc.querySelectorAll('tbody td').length, 7);
  assert.match(
    render([]).body.textContent ?? '',
    /Нет зарегистрированных резервных копий/
  );
});
