import { readdirSync, readFileSync } from 'node:fs';

const surfaces = [
  {
    root: 'apps/next-admin/packages/digital-key/src',
    extension: '.tsx',
    grid: /<DataTableShell\b/,
  },
  {
    root: 'crates/modules/rustok-digital-key/admin/src/ui/leptos',
    extension: '.rs',
    grid: /<DataGrid\b/,
  },
];

const errors = [];
for (const { root, extension, grid } of surfaces) {
  for (const file of readdirSync(root, { recursive: true })) {
    if (!file.endsWith(extension)) continue;
    const path = `${root}/${file}`;
    const source = readFileSync(path, 'utf8');
    if (/<\s*(?:table|Table)(?=[\s>/])/.test(source)) {
      errors.push(`${path}: use the shared grid for module tables`);
    }
    if ((file === `inventory${extension}` || file === `orders${extension}`) && !grid.test(source)) {
      errors.push(`${path}: expected the shared grid`);
    }
  }
}

if (errors.length > 0) {
  console.error(errors.join('\n'));
  process.exitCode = 1;
} else {
  console.log('Digital key admin tables use the shared grid.');
}
