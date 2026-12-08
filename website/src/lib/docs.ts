/**
 * The docs are docs/guide/*.md, rendered as they are. This module orders them into the sidebar and
 * adapts the rendered HTML to the site: links between guide pages become site routes, tables scroll
 * inside their own region, and every heading links to itself.
 */
import { REPO } from './site';

export interface NavGroup { label: string; items: { slug: string; label: string }[] }

/** Sidebar order and grouping. `readme` (the guide's own index) is the docs home at /docs. */
export const NAV: NavGroup[] = [
  {
    label: 'Getting started',
    items: [
      { slug: 'readme', label: 'Overview' },
      { slug: 'getting-started', label: 'Getting started' },
      { slug: 'examples', label: 'Examples' },
    ],
  },
  {
    label: 'Concepts',
    items: [
      { slug: 'modules', label: 'C++20 modules' },
      { slug: 'dependencies', label: 'Dependencies' },
      { slug: 'workspaces', label: 'Workspaces' },
      { slug: 'caching', label: 'Build cache' },
    ],
  },
  {
    label: 'Guides',
    items: [
      { slug: 'building', label: 'Building' },
      { slug: 'testing', label: 'Testing' },
      { slug: 'remote-cache', label: 'Remote cache server' },
      { slug: 'security', label: 'Security' },
      { slug: 'publishing', label: 'Publishing' },
      { slug: 'plugins', label: 'Plugins' },
      { slug: 'ide-integration', label: 'IDE integration' },
    ],
  },
  {
    label: 'Reference',
    items: [
      { slug: 'configuration', label: 'Configuration' },
      { slug: 'cli-reference', label: 'CLI reference' },
      { slug: 'toolchains', label: 'Toolchains' },
    ],
  },
];

export const ORDER = NAV.flatMap((g) => g.items);

export const docHref = (slug: string) => (slug === 'readme' ? '/docs' : `/docs/${slug}`);

/** The source file a page is rendered from: its id is the file name, lower-cased (README.md → readme). */
export const sourceFile = (slug: string) => (slug === 'readme' ? 'README.md' : `${slug}.md`);
export const editUrl = (slug: string) => `${REPO}/edit/main/docs/guide/${sourceFile(slug)}`;

const decode = (s: string) =>
  s.replace(/<[^>]+>/g, '').replace(/&amp;/g, '&').replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"').replace(/&#39;/g, "'");

/** The page's title: its Markdown `# ` heading. */
export function titleOf(html: string): string {
  const m = /<h1[^>]*>([\s\S]*?)<\/h1>/.exec(html);
  if (!m) throw new Error('A guide page has no # title');
  return decode(m[1]!).trim();
}

/** The page's description: the first paragraph under the title, as plain text. */
export function descriptionOf(html: string): string {
  const m = /<\/h1>\s*<p>([\s\S]*?)<\/p>/.exec(html);
  const text = decode(m?.[1] ?? '').replace(/\s+/g, ' ').trim();
  return text.length > 200 ? text.slice(0, 197).replace(/\s+\S*$/, '') + '…' : text;
}

/**
 * Where a link in a guide page goes on the site. Guide pages (`x.md#f`) become /docs/x#f; anything
 * else in the repository (`../plan.md`, `../../examples/plugin/`) goes to the file on GitHub.
 */
export function rewriteHref(href: string, known: ReadonlySet<string>): string {
  if (/^([a-z][a-z0-9+.-]*:|#|\/\/)/i.test(href)) return href;
  const url = new URL(href, 'https://repo.invalid/docs/guide/');
  const path = url.pathname.replace(/^\//, '');
  const guide = /^docs\/guide\/([^/]+)\.md$/i.exec(path);
  if (guide) {
    const slug = guide[1]!.toLowerCase();
    if (!known.has(slug)) throw new Error(`Guide links to a page that does not exist: ${href}`);
    return docHref(slug) + url.hash;
  }
  const kind = path.endsWith('/') || !/\.[a-z0-9]+$/i.test(path) ? 'tree' : 'blob';
  return `${REPO}/${kind}/main/${path}${url.hash}`;
}

/** Adapt a rendered guide page to the site. Its h1 is dropped: the page head sets the title. */
export function adaptHtml(html: string, known: ReadonlySet<string>): string {
  let tables = 0;
  return html
    .replace(/<h1[^>]*>[\s\S]*?<\/h1>\s*/, '')
    .replace(/(<a\b[^>]*?\bhref=")([^"]+)(")/g, (_, a: string, href: string, b: string) => {
      const out = rewriteHref(href.replace(/&amp;/g, '&'), known);
      const external = /^https?:/.test(out);
      return `${a}${out.replace(/&/g, '&amp;')}${b}${external && !a.includes('rel=') ? ' rel="noopener"' : ''}`;
    })
    .replace(/<h([2-4]) id="([^"]+)">([\s\S]*?)<\/h\1>/g, (_, n: string, id: string, inner: string) =>
      `<h${n} id="${id}"><a class="anchor" href="#${id}">${inner}</a></h${n}>`,
    )
    .replace(/<table>/g, () => `<div class="table-wrap" role="region" tabindex="0" aria-label="Table ${++tables}"><table>`)
    .replace(/<\/table>/g, '</table></div>');
}
