import type { APIRoute } from 'astro';
import { ogRoutes, renderOgPng } from '../../lib/og';
import { sortedPosts } from '../../lib/releases';

export async function getStaticPaths() {
  const posts = (await sortedPosts()).map((p) => ({ id: p.id, ...p.data }));
  return ogRoutes(posts).map((r) => ({ params: { route: r.route }, props: { input: r } }));
}

export const GET: APIRoute = async ({ props }) =>
  new Response(Buffer.from(await renderOgPng(props.input)), { headers: { 'Content-Type': 'image/png' } });
