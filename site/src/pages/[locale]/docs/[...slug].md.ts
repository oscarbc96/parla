import type { APIRoute, GetStaticPaths, InferGetStaticPropsType } from "astro";
import { nonDefaultLocales } from "@/i18n";
import { docsEntries } from "@/lib/docs-routes";
import { getDocsLlms } from "@/lib/source";

export const prerender = true;

export const getStaticPaths = (() =>
  docsEntries(nonDefaultLocales).map(({ locale, mdSlug, page, view }) => ({
    params: { locale, slug: mdSlug },
    props: { page, view },
  }))) satisfies GetStaticPaths;

export const GET: APIRoute<
  InferGetStaticPropsType<typeof getStaticPaths>
> = async ({ props: { page, view } }) =>
  new Response(await getDocsLlms(view).page(page), {
    headers: { "Content-Type": "text/markdown; charset=utf-8" },
  });
