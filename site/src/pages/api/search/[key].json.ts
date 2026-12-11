import type { APIRoute, GetStaticPaths } from "astro";
import { createFromSource } from "fumadocs-core/search/server";
import { extraViews, type DocsView } from "@/lib/source";

export const prerender = true;

/**
 * One static index per non-default version of a section, keyed
 * `<section>-<segment>` (`desktop-next`, `server-v0.1`); the default view's
 * is `/api/search.json`.
 */
export const getStaticPaths = (() =>
  extraViews.map((view) => ({
    params: { key: view.key },
    props: { view },
  }))) satisfies GetStaticPaths;

export const GET: APIRoute<{ view: DocsView }> = ({ props }) =>
  createFromSource(props.view.source, {
    localeMap: { en: "english", es: "spanish" },
  }).staticGET();
