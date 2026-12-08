import { defineConfig } from 'astro/config';
import sitemap from '@astrojs/sitemap';
import { satteri } from '@astrojs/markdown-satteri';

import { codeTheme } from './src/lib/code-theme.mjs';

const cmodLight = codeTheme();

export default defineConfig({
  site: 'https://cmod-lang.vercel.app',
  output: 'static',
  trailingSlash: 'never',
  build: { format: 'directory' },
  // The guide is plain Markdown on GitHub too: keep its quotes and `--flags` exactly as written.
  markdown: {
    processor: satteri({ features: { smartPunctuation: false } }),
    shikiConfig: {
      theme: cmodLight,
      langAlias: { caddyfile: 'nginx', tap: 'text', elisp: 'emacs-lisp' },
    },
  },
  integrations: [sitemap({ filter: (page) => !/\/404$/.test(new URL(page).pathname) })],
});
