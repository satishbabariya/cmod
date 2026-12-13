import type { APIRoute } from 'astro';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { repoRoot } from '../lib/site';

/** CHANGELOG.md, byte for byte as it is at the repository root, at /changelog.md. */
export const GET: APIRoute = () =>
  new Response(readFileSync(join(repoRoot(), 'CHANGELOG.md')), {
    headers: { 'Content-Type': 'text/markdown; charset=utf-8' },
  });
