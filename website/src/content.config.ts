import { defineCollection } from 'astro:content';
import { glob } from 'astro/loaders';

/**
 * The user guide lives in the repository at docs/guide/*.md and is rendered from there, so the
 * docs on the site and on GitHub are the same files. README.md is the guide's index (/docs).
 */
const guide = defineCollection({
  loader: glob({ pattern: '*.md', base: '../docs/guide' }),
});

export const collections = { guide };
