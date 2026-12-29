/** The requests that are not for the demo page's own files (`base` ends with `/demo/`). */
export function foreignRequests(urls: string[], base: string): string[] {
  return urls.filter((u) => !(u.startsWith(base) || u.startsWith("data:") || u.startsWith("blob:")));
}
