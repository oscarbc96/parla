import { defineCollection } from "astro:content";
import { metaLoader, pageLoader } from "@fumadocs/astro/loaders";
import {
  allCollections,
  loadVersions,
  metaCollectionName,
} from "@/lib/docs-versions";

/**
 * One page and one meta collection for the working docs (`docs`/`meta`) and
 * for each frozen snapshot of a section (`<section>_v<X>_<Y>` and
 * `<section>_v<X>_<Y>_meta`).
 */
export const collections = Object.fromEntries(
  allCollections(loadVersions()).flatMap(({ collection }) => [
    [collection, defineCollection({ loader: pageLoader(collection) })],
    [
      metaCollectionName(collection),
      defineCollection({ loader: metaLoader(collection) }),
    ],
  ]),
);
