import type { APIRoute } from 'astro';
import { getCollection } from 'astro:content';
import { NAV, descriptionOf, titleOf } from '../lib/docs';
import { REPO, SITE_URL } from '../lib/site';
import { postHref, sortedPosts } from '../lib/releases';

/**
 * llms.txt (llmstxt.org): the docs pages, grouped as in the sidebar, then the changelog and the release
 * posts, newest first, each with its Markdown URL.
 */
export const GET: APIRoute = async () => {
  const guide = new Map((await getCollection('guide')).map((e) => [e.id, e.rendered?.html ?? '']));
  const lines = [
    '# cmod',
    '',
    '> Cargo-inspired, Git-native package and build tool for modern C++20 modules.',
    '',
    `Every page below is a Markdown file from ${REPO}: the user guide (docs/guide/), CHANGELOG.md and the release posts (blog/).`,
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
  lines.push('## Releases', '');
  lines.push(`- [Changelog](${SITE_URL}/changelog.md): every release, newest first (CHANGELOG.md in ${REPO}).`);
  for (const p of await sortedPosts()) lines.push(`- [${p.data.title}](${SITE_URL}${postHref(p.id)}.md): ${p.data.summary}`);
  lines.push('');
  return new Response(lines.join('\n'), { headers: { 'Content-Type': 'text/plain; charset=utf-8' } });
};
