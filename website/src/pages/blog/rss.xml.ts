import type { APIRoute } from 'astro';
import { SITE_URL } from '../../lib/site';
import { absoluteHtml, adaptPostHtml, postHref, sortedPosts } from '../../lib/releases';

const esc = (s: string) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
const cdata = (s: string) => `<![CDATA[${s.replace(/]]>/g, ']]]]><![CDATA[>')}]]>`;

/** RSS 2.0: every release post, newest release first, with its full text. */
export const GET: APIRoute = async () => {
  const posts = await sortedPosts();
  const items = posts.map((p) => {
    const url = SITE_URL + postHref(p.id);
    return [
      '    <item>',
      `      <title>${esc(p.data.title.replace(/`/g, ''))}</title>`,
      `      <link>${url}</link>`,
      `      <guid isPermaLink="true">${url}</guid>`,
      `      <pubDate>${p.data.date.toUTCString()}</pubDate>`,
      `      <description>${esc(p.data.summary.replace(/`/g, ''))}</description>`,
      `      <content:encoded>${cdata(absoluteHtml(adaptPostHtml(p.rendered?.html ?? ''), url))}</content:encoded>`,
      '    </item>',
    ].join('\n');
  });
  const xml = [
    '<?xml version="1.0" encoding="utf-8"?>',
    '<rss version="2.0" xmlns:atom="http://www.w3.org/2005/Atom" xmlns:content="http://purl.org/rss/1.0/modules/content/">',
    '  <channel>',
    '    <title>cmod blog</title>',
    `    <link>${SITE_URL}/blog</link>`,
    '    <description>Release notes for each cmod release.</description>',
    '    <language>en</language>',
    `    <atom:link href="${SITE_URL}/blog/rss.xml" rel="self" type="application/rss+xml" />`,
    ...(posts[0] ? [`    <lastBuildDate>${posts.reduce((d, p) => (p.data.date > d ? p.data.date : d), posts[0].data.date).toUTCString()}</lastBuildDate>`] : []),
    ...items,
    '  </channel>',
    '</rss>',
    '',
  ].join('\n');
  return new Response(xml, { headers: { 'Content-Type': 'application/rss+xml; charset=utf-8' } });
};
