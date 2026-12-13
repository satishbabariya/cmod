import type { APIRoute } from 'astro';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { sortedPosts } from '../../lib/releases';
import { repoRoot } from '../../lib/site';

/** Each post's Markdown, byte for byte as it is in blog/, at /blog/<id>.md. */
export async function getStaticPaths() {
  return (await sortedPosts()).map((p) => ({ params: { slug: p.id } }));
}

export const GET: APIRoute = ({ params }) =>
  new Response(readFileSync(join(repoRoot(), 'blog', `${params.slug}.md`)), {
    headers: { 'Content-Type': 'text/markdown; charset=utf-8' },
  });
