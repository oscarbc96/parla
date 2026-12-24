/**
 * The text of the marketing pages. It is not part of the UI strings because the
 * docs islands bundle those, and the docs script budget is tight.
 */
import { defaultLocale, isLocale } from "@/i18n";
import { ca } from "@/i18n/marketing/ca";
import { en } from "@/i18n/marketing/en";
import { es } from "@/i18n/marketing/es";
import type { Marketing } from "@/i18n/ui";

const marketing: Record<string, Marketing> = { en, es, ca };

export function getMarketing(locale: string | undefined): Marketing {
  return marketing[isLocale(locale) ? locale : defaultLocale];
}
