# cmod website

The site at <https://cmod-lang.vercel.app>: a landing page and the documentation. Astro, static output, pnpm.

The docs are not copied here. `src/content.config.ts` loads `../docs/guide/*.md` at build time, so the
guide on GitHub and the guide on the site are the same files: edit `docs/guide/`, rebuild, done. Links
between guide pages (`dependencies.md#vendoring`) become site routes (`/docs/dependencies#vendoring`);
links to other files in the repository go to them on GitHub. The sidebar order lives in `src/lib/docs.ts`,
and the build fails if a guide page is missing from it. The version in the header is read from
`../CHANGELOG.md`.

Each guide page is also served as its source Markdown at `/docs/<slug>.md` ("Copy as markdown" on every
page copies it), and `/llms.txt` lists those files. Search is static: `pnpm build` runs Pagefind over
`dist/` after the Astro build, indexing only the docs articles (`data-pagefind-body`); the dialog
(⌘K / Ctrl+K or `/`) reads the index through Pagefind's JS API. In `pnpm dev` there is no index, so
search says so; use `pnpm build && pnpm preview` to try it.

## Run

```bash
cd website
pnpm install
pnpm dev        # http://localhost:4321
```

## Build and check

```bash
pnpm build                                  # static site in dist/, then the Pagefind index
pnpm preview --port 4329 &                  # serve dist/
pnpm links                                  # linkinator: every internal link resolves
pnpm anchors                                # every #fragment resolves to an id
node scripts/check-pages.mjs http://localhost:4329   # overflow at 320px and 200% text, axe (WCAG 2.1 AA), search dialog included
node scripts/screenshots.mjs http://localhost:4329 shots
```

The page checks and screenshots use the installed Google Chrome (`channel: 'chrome'`), not a downloaded browser.

## Deploy

Vercel project `cmod-lang`. The build reads `../docs/guide` and `../CHANGELOG.md`, which sit outside this
folder, so build locally and upload the output:

```bash
cd website
npx vercel build            # preview build into .vercel/output
npx vercel deploy --prebuilt
npx vercel build --prod && npx vercel deploy --prebuilt --prod   # production
```

A Git-connected build also works if the project's Root Directory is `website` and "Include files outside
the root directory" is on. `vercel.json` sets the output (`dist`) and clean URLs without trailing slashes.

## Design

The design language is nomuq.com's (`DESIGN.md` there): one framed column ruled by hairlines, Instrument
Sans and Geist Mono, square black buttons with a drawn chevron, colour only on plates, isometric drawings
generated at build time (`src/lib/iso.ts`). cmod's accent is cobalt; colours live in
`src/styles/tokens.css` only, and code is highlighted with a Shiki theme built from them
(`src/lib/code-theme.mjs`).
