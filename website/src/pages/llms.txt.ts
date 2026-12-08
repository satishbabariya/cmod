import type { APIRoute } from 'astro';
import { getCollection } from 'astro:content';
import { NAV, descriptionOf, titleOf } from '../lib/docs';
import { REPO, SITE_URL } from '../lib/site';

/** llms.txt (llmstxt.org): the docs pages, grouped as in the sidebar, each with its Markdown URL. */
export const GET: APIRoute = async () => {
  const guide = new Map((await getCollection('guide')).map((e) => [e.id, e.rendered?.html ?? '']));
  const lines = [
    '# cmod',
    '',
    '> Cargo-inspired, Git-native package and build tool for modern C++20 modules.',
    '',
    `Every page below is the Markdown source of the cmod user guide (docs/guide/ in ${REPO}).`,
    '',
  ];
  for (const g of NAV) {
    lines.push(`## ${g.label}`, '');
    for (const it of g.items) {
      const html = guide.get(it.slug)!;
      lines.push(`- [${titleOf(html)}](${SITE_URL}/docs/${it.slug}.md): ${descriptionOf(html)}`);
    }
    lines.push('');
  }
  return new Response(lines.join('\n'), { headers: { 'Content-Type': 'text/plain; charset=utf-8' } });
};
