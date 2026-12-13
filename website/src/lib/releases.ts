/**
 * Releases on the site: the posts in blog/ (one per release) and CHANGELOG.md, both read from the
 * repository at build time. This module orders the posts, ties them to their CHANGELOG entries, and
 * adapts the rendered HTML of both to the site.
 */
import { getCollection, getEntry, type CollectionEntry } from 'astro:content';
import { REPO, SITE_URL } from './site';

export type Post = CollectionEntry<'blog'>;

/** A release's id on the site, from its version: 0.1.0-alpha.18 → v0-1-0-alpha-18. */
export const releaseId = (version: string) => `v${version.replace(/\./g, '-')}`;
export const postHref = (id: string) => `/blog/${id}`;
export const changelogHref = (version: string) => `/changelog#${releaseId(version)}`;
export const githubRelease = (version: string) => `${REPO}/releases/tag/v${version}`;
/** A date as YYYY-MM-DD, in UTC: a YAML date is midnight UTC. */
export const isoDate = (d: Date) => d.toISOString().slice(0, 10);

/** Semantic-version order, prereleases before their release (0.1.0-alpha.9 < 0.1.0-alpha.10 < 0.1.0). */
export function compareVersions(a: string, b: string): number {
  const parse = (v: string) => {
    const dash = v.indexOf('-');
    const core = dash < 0 ? v : v.slice(0, dash);
    return { core: core.split('.').map(Number), pre: dash < 0 ? null : v.slice(dash + 1).split('.') };
  };
  const x = parse(a);
  const y = parse(b);
  for (let i = 0; i < 3; i++) {
    const d = (x.core[i] ?? 0) - (y.core[i] ?? 0);
    if (d) return d;
  }
  if (!x.pre || !y.pre) return (x.pre ? -1 : 0) - (y.pre ? -1 : 0);
  for (let i = 0; i < Math.max(x.pre.length, y.pre.length); i++) {
    const p = x.pre[i];
    const q = y.pre[i];
    if (p === undefined || q === undefined) return p === undefined ? -1 : 1;
    const np = /^\d+$/.test(p);
    const nq = /^\d+$/.test(q);
    if (np && nq) { if (Number(p) !== Number(q)) return Number(p) - Number(q); continue; }
    if (np !== nq) return np ? -1 : 1;
    if (p !== q) return p < q ? -1 : 1;
  }
  return 0;
}

/**
 * Every post, newest release first. Several releases can share a date, so the order is the version's;
 * the date only breaks a tie. A post's file name must be its version's id.
 */
export async function sortedPosts(): Promise<Post[]> {
  const posts = await getCollection('blog');
  for (const p of posts) {
    const want = releaseId(p.data.version);
    if (p.id !== want) throw new Error(`blog/${p.id}.md is the post for ${p.data.version}: name it blog/${want}.md`);
  }
  return posts.sort(
    (a, b) => compareVersions(b.data.version, a.data.version) || b.data.date.getTime() - a.data.date.getTime(),
  );
}

/** The post for a version, if one has been written. */
export async function postFor(version: string): Promise<Post | undefined> {
  return (await sortedPosts()).find((p) => p.data.version === version);
}

/** A post's title without the "cmod <version>: " that every title starts with. */
export const shortTitle = (p: Post) =>
  p.data.title.replace(new RegExp(`^cmod ${p.data.version.replace(/\./g, '\\.')}:\\s*`), '');

/**
 * Where a link in a post or in CHANGELOG.md goes on the site. Links to the site itself become
 * site-relative, so the link checks see them. A relative link is resolved in the repository, against
 * the file's folder: a guide page becomes /docs/<slug>, a post /blog/<id>, anything else the file on
 * GitHub.
 */
export function releaseHref(href: string, dir: string): string {
  if (href.startsWith(SITE_URL + '/') || href === SITE_URL) return href.slice(SITE_URL.length) || '/';
  if (/^([a-z][a-z0-9+.-]*:|#|\/)/i.test(href)) return href;
  const url = new URL(href, `https://repo.invalid/${dir}`);
  const path = url.pathname.replace(/^\//, '');
  const guide = /^docs\/guide\/([^/]+)\.md$/i.exec(path);
  if (guide) {
    const slug = guide[1]!.toLowerCase();
    return (slug === 'readme' ? '/docs' : `/docs/${slug}`) + url.hash;
  }
  const post = /^blog\/([^/]+)\.md$/i.exec(path);
  if (post) return postHref(post[1]!) + url.hash;
  if (path === 'CHANGELOG.md') return '/changelog' + url.hash;
  const kind = path.endsWith('/') || !/\.[a-z0-9]+$/i.test(path) ? 'tree' : 'blob';
  return `${REPO}/${kind}/main/${path}${url.hash}`;
}

/** Links rewritten by releaseHref; links that leave the site get rel="noopener". */
function adaptLinks(html: string, dir: string): string {
  return html.replace(/(<a\b[^>]*?\bhref=")([^"]+)(")/g, (_, a: string, href: string, b: string) => {
    const out = releaseHref(href.replace(/&amp;/g, '&'), dir);
    const external = /^https?:/.test(out);
    return `${a}${out.replace(/&/g, '&amp;')}${b}${external && !a.includes('rel=') ? ' rel="noopener"' : ''}`;
  });
}

let tableCount = 0;
/** Wide tables scroll inside their own labelled region, as in the docs. */
const wrapTables = (html: string) =>
  html
    .replace(/<table>/g, () => `<div class="table-wrap" role="region" tabindex="0" aria-label="Table ${++tableCount}"><table>`)
    .replace(/<\/table>/g, '</table></div>');

const selfLink = (n: string, id: string, inner: string) => `<h${n} id="${id}"><a class="anchor" href="#${id}">${inner}</a></h${n}>`;

/** A rendered post, adapted to the site. A post has no # title (the page sets it); one is dropped if present. */
export function adaptPostHtml(html: string): string {
  tableCount = 0;
  const out = adaptLinks(html.replace(/<h1[^>]*>[\s\S]*?<\/h1>\s*/, ''), 'blog/').replace(
    /<h([2-4]) id="([^"]+)">([\s\S]*?)<\/h\1>/g,
    (_, n: string, id: string, inner: string) => selfLink(n, id, inner),
  );
  return wrapTables(out);
}

/**
 * As an absolute-link HTML fragment, for the RSS feed: readers resolve nothing against the site.
 * A fragment link (`#upgrading`, a heading's own link) is resolved against `url`, the item's address.
 */
export function absoluteHtml(html: string, url: string): string {
  return html.replace(/(\b(?:href|src)=")([/#][^"]*)"/g, (_, a: string, ref: string) =>
    `${a}${ref.startsWith('#') ? url : SITE_URL}${ref}"`,
  );
}

export interface ChangelogRelease {
  version: string;
  date: string;
  /** The entry's anchor on /changelog, the same as its post's id. */
  id: string;
  /** The entry's body, its headings and links adapted to the site. */
  html: string;
}

/**
 * Entries in CHANGELOG.md that are not releases. `[0.1.0] - 2025-01-01` at the bottom is the
 * project's first plan, written before the alpha releases: there is no v0.1.0 tag.
 */
const NOT_RELEASED = new Set(['0.1.0']);

const decode = (s: string) =>
  s.replace(/<[^>]+>/g, '').replace(/&amp;/g, '&').replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"').replace(/&#39;/g, "'");

/** `(#237)` and `#22` in prose link to the issue or pull request (GitHub redirects either way). */
function linkIssues(html: string): string {
  return html
    .split(/(<code[\s\S]*?<\/code>|<pre[\s\S]*?<\/pre>|<a\b[\s\S]*?<\/a>|<[^>]+>)/)
    .map((part) =>
      part.startsWith('<')
        ? part
        : part.replace(/(^|[\s(,;])#(\d+)\b/g, (_, pre: string, n: string) => `${pre}<a href="${REPO}/issues/${n}" rel="noopener">#${n}</a>`),
    )
    .join('');
}

/** CHANGELOG.md, rendered: the text above the first entry, and the released entries, newest first. */
export async function changelog(): Promise<{ intro: string; releases: ChangelogRelease[] }> {
  const entry = await getEntry('changelog', 'changelog');
  if (!entry) throw new Error('CHANGELOG.md was not loaded');
  const html = adaptLinks((entry.rendered?.html ?? '').replace(/<h1[^>]*>[\s\S]*?<\/h1>\s*/, ''), '');
  const [intro = '', ...chunks] = html.split(/(?=<h2\b)/);
  const releases: ChangelogRelease[] = [];
  for (const chunk of chunks) {
    const m = /^<h2[^>]*>([\s\S]*?)<\/h2>\s*/.exec(chunk);
    if (!m) continue;
    const head = decode(m[1]!).trim();
    const v = /^\[?([0-9][^\]\s]*)\]?\s+-\s+(\d{4}-\d{2}-\d{2})$/.exec(head);
    // [Unreleased] and anything else that is not "[version] - date" is not a release.
    if (!v || NOT_RELEASED.has(v[1]!)) continue;
    const [, version, date] = v as unknown as [string, string, string];
    const id = releaseId(version);
    const seen = new Map<string, number>();
    tableCount = 0;
    const body = chunk
      .slice(m[0].length)
      .replace(/<h([3-4]) id="[^"]*">([\s\S]*?)<\/h\1>/g, (_, n: string, inner: string) => {
        const base = `${id}-${decode(inner).toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '')}`;
        const k = seen.get(base) ?? 0;
        seen.set(base, k + 1);
        return selfLink(n, k ? `${base}-${k}` : base, inner);
      });
    releases.push({ version, date, id, html: wrapTables(linkIssues(body)).replace(/aria-label="Table (\d+)"/g, `aria-label="Table $1, ${version}"`) });
  }
  return { intro: linkIssues(intro), releases };
}
