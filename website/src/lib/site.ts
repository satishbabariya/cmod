import { readFileSync } from 'node:fs';
import { join } from 'node:path';

/** Everything about the site that is not copy. The repository is the source of truth for both. */
export const REPO = 'https://github.com/satishbabariya/cmod';
export const SITE_URL = 'https://cmod-lang.vercel.app';
export const INSTALL = 'curl -sSf https://raw.githubusercontent.com/satishbabariya/cmod/main/install.sh | sh';

/** The repository root, one level above website/. */
export const repoRoot = () => join(process.cwd(), '..');

export interface Release {
  version: string;
  date: string;
  /** The first paragraph of the entry: what the release does. */
  summary: string;
  /** GitHub's anchor for the entry's heading in CHANGELOG.md. */
  anchor: string;
}

/** The newest released entry in CHANGELOG.md (Keep a Changelog: `## [x.y.z] - date`). */
export function latestRelease(): Release {
  const md = readFileSync(join(repoRoot(), 'CHANGELOG.md'), 'utf8');
  const m = /^## \[(\d[^\]]*)\] - (\d{4}-\d{2}-\d{2})\s*\n+([^\n]+)/m.exec(md);
  if (!m) throw new Error('CHANGELOG.md has no released entry');
  const [, version, date, summary] = m as unknown as [string, string, string, string];
  const anchor = `${version} - ${date}`.toLowerCase().replace(/[^a-z0-9 -]/g, '').replace(/ /g, '-');
  return { version, date, summary, anchor };
}
