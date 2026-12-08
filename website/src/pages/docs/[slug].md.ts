import type { APIRoute } from 'astro';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { ORDER, sourceFile } from '../../lib/docs';
import { repoRoot } from '../../lib/site';

/** Each guide page's Markdown, byte for byte as it is in docs/guide/, at /docs/<slug>.md. */
export function getStaticPaths() {
  return ORDER.map((o) => ({ params: { slug: o.slug } }));
}

export const GET: APIRoute = ({ params }) =>
  new Response(readFileSync(join(repoRoot(), 'docs/guide', sourceFile(params.slug!))), {
    headers: { 'Content-Type': 'text/markdown; charset=utf-8' },
  });
