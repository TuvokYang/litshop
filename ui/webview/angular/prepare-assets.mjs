import { cpSync, mkdirSync, readdirSync, unlinkSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { join } from 'node:path';

// Angular requires asset input below its workspace root. Stage the existing
// repository-owned SVG system without a second maintained copy or network
// fetch. Reconcile only this tool's generated regular SVG files.
const source = fileURLToPath(new URL('../static/icons/', import.meta.url));
const target = fileURLToPath(new URL('./src/generated/icons/', import.meta.url));
mkdirSync(target, { recursive: true });
const valid = name => /^[a-z0-9-]+\.svg$/.test(name);
const names = new Set(readdirSync(source, { withFileTypes: true })
  .filter(entry => entry.isFile() && valid(entry.name)).map(entry => entry.name));
for (const entry of readdirSync(target, { withFileTypes: true })) {
  if (!entry.isFile() || !valid(entry.name)) throw Error('Unexpected generated Angular icon entry');
  if (!names.has(entry.name)) unlinkSync(join(target, entry.name));
}
for (const name of names) cpSync(join(source, name), join(target, name));
