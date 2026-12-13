import { defineCollection } from 'astro:content';
import { glob } from 'astro/loaders';
import { z } from 'astro/zod';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

/**
 * The user guide lives in the repository at docs/guide/*.md and is rendered from there, so the
 * docs on the site and on GitHub are the same files. README.md is the guide's index (/docs).
 */
const guide = defineCollection({
  loader: glob({ pattern: '*.md', base: '../docs/guide' }),
});

/**
 * Release posts: blog/v0-1-0-alpha-N.md in the repository, one per release. The id is the file name
 * without .md, so the post is at /blog/<id>. The folder may be empty or missing.
 */
const blog = defineCollection({
  loader: glob({ pattern: '*.md', base: '../blog', generateId: ({ entry }) => entry.replace(/\.md$/, '') }),
  schema: z
    .object({
      title: z.string(),
      version: z.string(),
      // `date: 2026-12-13` unquoted is a YAML date; quoted it is a string. Both work.
      date: z.coerce.date(),
      summary: z.string(),
    })
    .strict(),
});

/**
 * CHANGELOG.md at the repository root, rendered with the site's Markdown settings. Read directly,
 * not through a glob over the repository root, so the dev server does not watch the whole repository.
 */
const changelog = defineCollection({
  loader: {
    name: 'changelog',
    load: async ({ store, renderMarkdown, watcher }) => {
      const path = join(process.cwd(), '..', 'CHANGELOG.md');
      const sync = async () => {
        const body = readFileSync(path, 'utf8');
        store.clear();
        store.set({ id: 'changelog', data: {}, body, rendered: await renderMarkdown(body) });
      };
      await sync();
      watcher?.add(path);
      watcher?.on('change', (changed) => { if (changed === path) void sync(); });
    },
  },
});

export const collections = { guide, blog, changelog };
