import satori from 'satori';
import { Resvg } from '@resvg/resvg-js';
import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { readTokens, type Figure } from './tokens';
import { renderScene, sceneByName } from './iso';
import { NAV, ORDER } from './docs';
import { repoRoot } from './site';

export interface OgInput {
  route: string;
  figure: Figure;
  title: string;
  subtitle: string;
  label: string;
}

const firstLine = (md: string, re: RegExp) => (re.exec(md)?.[1] ?? '').replace(/`/g, '').replace(/\*\*/g, '').trim();

/** What a release post's card needs: src/pages/og passes the blog collection in. */
export interface OgPost { id: string; version: string; title: string; summary: string }

/** Every page's share card: the home page, the docs home, each guide page, the blog, its posts and the changelog. */
export function ogRoutes(posts: OgPost[] = []): OgInput[] {
  const dir = join(repoRoot(), 'docs/guide');
  const files = new Map(readdirSync(dir).filter((f) => f.endsWith('.md')).map((f) => [f.replace(/\.md$/, '').toLowerCase(), f]));
  const scenes: Figure[] = [
    { scene: 'modules', plate: 'cobalt' },
    { scene: 'layers', plate: 'moss' },
    { scene: 'pipeline', plate: 'carbon' },
    { scene: 'packages', plate: 'cobalt' },
  ];
  const docs = ORDER.filter((o) => o.slug !== 'readme').map((o, i): OgInput => {
    const md = readFileSync(join(dir, files.get(o.slug)!), 'utf8');
    const group = NAV.find((g) => g.items.includes(o))!.label;
    return {
      route: `docs/${o.slug}`,
      figure: scenes[i % scenes.length]!,
      title: firstLine(md, /^# (.+)$/m),
      subtitle: firstLine(md, /^# .+\n+([^\n#][^\n]*)/m),
      label: `DOCS · ${group.toUpperCase()}`,
    };
  });
  return [
    {
      route: 'index',
      figure: { scene: 'graph', plate: 'cobalt' },
      title: 'C++ has modules now.',
      subtitle: 'Cargo-inspired, Git-native package and build tool for modern C++20 modules.',
      label: 'PACKAGE AND BUILD TOOL',
    },
    {
      route: 'docs',
      figure: { scene: 'steps', plate: 'cobalt' },
      title: 'cmod documentation',
      subtitle: 'From a first module to workspaces, caching, security and the full CLI.',
      label: 'DOCS',
    },
    ...docs,
    {
      route: 'blog',
      figure: { scene: 'layers', plate: 'moss' },
      title: 'cmod blog',
      subtitle: 'One post per release: what changed, how to use it, and what to change when you upgrade.',
      label: 'BLOG',
    },
    {
      route: 'changelog',
      figure: { scene: 'pipeline', plate: 'carbon' },
      title: 'Changelog',
      subtitle: 'Every cmod release, newest first.',
      label: 'CHANGELOG',
    },
    ...posts.map((p, i): OgInput => ({
      route: `blog/${p.id}`,
      figure: scenes[i % scenes.length]!,
      // Every title starts with "cmod <version>: "; the label carries the version.
      title: p.title.replace(/^cmod \S+:\s*/, '').replace(/`/g, ''),
      subtitle: p.summary.replace(/`/g, ''),
      label: `RELEASE · ${p.version.toUpperCase()}`,
    })),
  ];
}

const font = (pkg: string, file: string) => readFileSync(join(process.cwd(), 'node_modules/@fontsource', pkg, 'files', file));

type Node = { type: string; props: Record<string, unknown> };
const h = (type: string, style: Record<string, unknown>, children?: unknown): Node => ({
  type,
  props: { style: { display: 'flex', ...style }, children },
});

const MARK = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 18"><path d="M8 1 15 5 8 9 1 5z" fill="#657de9"/><path d="M1 5 8 9v8L1 13z" fill="#2346e0"/><path d="M8 9 15 5v8l-7 4z" fill="#1a34a8"/></svg>`;

export async function renderOgPng(input: OgInput): Promise<Uint8Array> {
  const t = readTokens();
  const plate = t[input.figure.plate]!;
  const svg = renderScene(sceneByName(input.figure.scene), { unit: 22, plate, accent: t.cobalt!, muted: t.muted! });
  const art = `data:image/svg+xml;base64,${Buffer.from(svg).toString('base64')}`;
  const [, , vw = 1, vh = 1] = /viewBox="([^"]+)"/.exec(svg)![1]!.split(' ').map(Number);
  const scale = Math.min(340 / vw, 340 / vh);
  const mono = { fontFamily: 'Geist Mono', fontSize: 20, fontWeight: 500, color: t.muted, letterSpacing: 0.5 };
  const rule = (style: Record<string, unknown>) => h('div', { position: 'absolute', background: t.line, ...style });
  const grid = (step: number, alpha: number) => [
    ...Array.from({ length: Math.ceil(430 / step) }, (_, i) => h('div', { position: 'absolute', left: i * step, top: 0, width: 1, height: 630, background: `rgba(255,255,255,${alpha})` })),
    ...Array.from({ length: Math.ceil(630 / step) }, (_, i) => h('div', { position: 'absolute', top: i * step, left: 0, height: 1, width: 430, background: `rgba(255,255,255,${alpha})` })),
  ];
  const mark = `data:image/svg+xml;base64,${Buffer.from(MARK).toString('base64')}`;
  const tree = h('div', { width: 1200, height: 630, position: 'relative', background: t.bg, color: t.ink, fontFamily: 'Instrument Sans' }, [
    rule({ left: 56, top: 0, width: 1, height: 630 }),
    rule({ left: 56, top: 84, width: 1144, height: 1 }),
    // header: the mark and wordmark, as on the site
    h('div', { position: 'absolute', left: 88, top: 22, alignItems: 'center', fontSize: 34, fontWeight: 500, letterSpacing: -1 }, [
      { type: 'img', props: { src: mark, width: 30, height: 34, style: { marginRight: 14 } } },
      h('span', {}, 'cmod'),
    ]),
    // the plate, bleeding off the right edge
    h('div', { position: 'absolute', left: 770, top: 85, width: 430, height: 545, background: plate, overflow: 'hidden' }, [
      ...grid(64, 0.13),
      { type: 'img', props: { src: art, width: vw * scale, height: vh * scale, style: { position: 'absolute', left: (430 - vw * scale) / 2, top: (545 - vh * scale) / 2 } } },
    ]),
    h('div', { position: 'absolute', left: 88, top: 150, width: 640, flexDirection: 'column' }, [
      h('div', { ...mono, marginBottom: 28 }, input.label),
      h('div', { fontSize: input.title.length > 28 ? 60 : 76, fontWeight: 500, lineHeight: 1.06, letterSpacing: -2.4 }, input.title),
      h('div', { fontSize: 28, color: t.muted, marginTop: 28, lineHeight: 1.35, letterSpacing: -0.4 }, input.subtitle.length > 150 ? input.subtitle.slice(0, 147).replace(/\s+\S*$/, '') + '…' : input.subtitle),
    ]),
  ]);
  const svgOut = await satori(tree as never, {
    width: 1200,
    height: 630,
    fonts: [
      { name: 'Instrument Sans', data: font('instrument-sans', 'instrument-sans-latin-400-normal.woff'), weight: 400, style: 'normal' },
      { name: 'Instrument Sans', data: font('instrument-sans', 'instrument-sans-latin-500-normal.woff'), weight: 500, style: 'normal' },
      { name: 'Geist Mono', data: font('geist-mono', 'geist-mono-latin-500-normal.woff'), weight: 500, style: 'normal' },
    ],
  });
  return new Uint8Array(new Resvg(svgOut).render().asPng());
}

/** The mark as a PNG, for the apple-touch-icon: the block on the page colour. */
export function renderIconPng(size: number): Uint8Array {
  const t = readTokens();
  const pad = size * 0.2;
  const inner = `<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" viewBox="0 0 ${size} ${size}"><rect width="${size}" height="${size}" fill="${t.bg}"/><g transform="translate(${pad + (size - 2 * pad - (size - 2 * pad) * 16 / 18) / 2} ${pad}) scale(${(size - 2 * pad) / 18})">${MARK.replace(/^<svg[^>]*>|<\/svg>$/g, '')}</g></svg>`;
  return new Uint8Array(new Resvg(inner).render().asPng());
}
