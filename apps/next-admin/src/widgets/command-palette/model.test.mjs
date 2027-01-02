import assert from 'node:assert/strict';
import test from 'node:test';
import { advanceShortcut, groupCommands, matchCommands } from './model.ts';

const action = (id, name, section, shortcut, keywords) => ({
  id,
  name,
  section,
  shortcut,
  keywords,
  perform() {}
});
const commands = [
  action('dashboard', 'Dashboard', 'Navigation', ['d', 'd']),
  action('modules', 'Modules', 'Navigation', ['g', 'm'], 'platform registry'),
  action('toggle', 'Toggle Theme', 'Theme', ['t', 't']),
  action('search', 'Café', 'Navigation', undefined, 'coffee')
];

test('local fuzzy matcher preserves diacritic, field and multi-token search', () => {
  assert.deepEqual(
    matchCommands(commands, '').map((x) => x.id),
    commands.map((x) => x.id)
  );
  assert.deepEqual(
    matchCommands(commands, 'cafe').map((x) => x.id),
    ['search']
  );
  assert.deepEqual(
    matchCommands(commands, 'registry modules').map((x) => x.id),
    ['modules']
  );
  assert.deepEqual(matchCommands(commands, 'unrelated'), []);
});

test('sections retain ranked command order and never create selectable headings', () => {
  assert.deepEqual(
    groupCommands(commands).map(([name, group]) => [
      name,
      group.map((x) => x.id)
    ]),
    [
      ['Navigation', ['dashboard', 'modules', 'search']],
      ['Theme', ['toggle']]
    ]
  );
});

test('only complete admitted shortcut sequences execute; collisions refuse dispatch', () => {
  assert.deepEqual(advanceShortcut(commands, [], 'g'), { pending: ['g'] });
  assert.deepEqual(advanceShortcut(commands, ['g'], 'm'), {
    action: commands[1],
    pending: []
  });
  assert.deepEqual(advanceShortcut(commands, ['g'], 't'), { pending: ['t'] });
  assert.deepEqual(advanceShortcut(commands, ['g'], 'x'), { pending: [] });
  assert.deepEqual(
    advanceShortcut(
      commands.filter((x) => x.id !== 'modules'),
      ['g'],
      'm'
    ),
    { pending: [] }
  );
  assert.deepEqual(
    advanceShortcut(
      [...commands, action('conflict', 'Conflict', 'Other', ['g', 'm'])],
      ['g'],
      'm'
    ),
    { pending: [] }
  );
});
