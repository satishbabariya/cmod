// Screenshots of the landing page, one docs page, the blog, one post and the changelog, desktop (1440)
// and mobile (390), with the installed Chrome. Usage: node scripts/screenshots.mjs [baseUrl] [outDir]
import { chromium } from 'playwright';
import { mkdirSync } from 'node:fs';

const base = process.argv[2] ?? 'http://localhost:4321';
const out = process.argv[3] ?? 'shots';
mkdirSync(out, { recursive: true });
const pages = [
  { name: 'landing', path: '/' },
  { name: 'docs-getting-started', path: '/docs/getting-started' },
  { name: 'blog', path: '/blog' },
  { name: 'blog-post', path: '/blog/v0-1-0-alpha-18' },
  { name: 'changelog', path: '/changelog' },
];
const viewports = [
  { name: 'desktop', width: 1440, height: 900 },
  { name: 'mobile', width: 390, height: 844 },
];
const browser = await chromium.launch({ channel: 'chrome' });
for (const v of viewports) {
  const ctx = await browser.newContext({ viewport: { width: v.width, height: v.height }, deviceScaleFactor: v.name === 'mobile' ? 2 : 1, reducedMotion: 'reduce' });
  const page = await ctx.newPage();
  for (const p of pages) {
    await page.goto(base + p.path, { waitUntil: 'networkidle' });
    await page.evaluate(() => document.fonts.ready);
    await page.screenshot({ path: `${out}/${p.name}-${v.name}.png`, fullPage: true });
    await page.screenshot({ path: `${out}/${p.name}-${v.name}-viewport.png` });
  }
  await ctx.close();
}
await browser.close();
console.log('saved to', out);
