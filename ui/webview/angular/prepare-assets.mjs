import { cpSync, mkdirSync, readdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { join } from 'node:path';

// Angular requires asset input below its workspace root. Stage the existing
// repository-owned SVG system without a second maintained copy or network fetch.
const source = fileURLToPath(new URL('../static/icons/', import.meta.url));
const target = fileURLToPath(new URL('./src/generated/icons/', import.meta.url));
mkdirSync(target, { recursive: true });
for (const entry of readdirSync(source, { withFileTypes: true })) {
  if (entry.isFile() && /^[a-z0-9-]+\.svg$/.test(entry.name)) {
    cpSync(join(source, entry.name), join(target, entry.name));
  }
}
