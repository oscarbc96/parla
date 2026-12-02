# Slack app links (`slack://`)

Slack documents a URL scheme for links into its desktop app, in its public
developer docs under Interactivity, "Deep linking into Slack". Parla handles
this scheme only when the user turns on **Open conversation links in Parla**
(`links.open_in_parla`, macOS app only; see the Settings docs). The provider
declares it in `slack::LINK_SCHEMES`, returned by the factory's
`link_schemes()`; the shell asks Launch Services to make Parla the scheme's
default handler, remembers the previous app, and gives the scheme back when the
switch is turned off.

## Documented forms

| Form                                         | Parla                                                       |
| -------------------------------------------- | ----------------------------------------------------------- |
| `slack://open`, `slack://open?team=<team>`   | Not opened; handed to the previous app                      |
| `slack://channel?team=<team>&id=<channel>`   | Opens the conversation in the signed-in workspace `<team>`  |
| `slack://user?team=<team>&id=<user>`         | Not opened (needs a DM lookup); handed to the previous app  |
| `slack://file?team=<team>&id=<file>`         | Not opened; handed to the previous app                      |
| `slack://share-file?team=<team>&id=<file>`   | Not opened; handed to the previous app                      |
| `slack://app?team=<team>&id=<app>[&tab=...]` | Not opened; handed to the previous app                      |

`<team>` is the workspace id, which is also the id of Parla's workspace key, so
`parse_permalink` returns it as the workspace hint and the shell matches it to a
signed-in account of the same provider. No documented form carries a message
timestamp or a thread, so a channel link opens the conversation at its latest
messages. Message permalinks stay on the web form
(`https://<workspace host>/archives/<channel>/p<ts>`), which only a browser can
be the handler for; pasting one into the quick switcher opens it in Parla.

The sign-in flow sees other, undocumented `slack://` links (the desktop handoff
in [auth](web-client/auth.md)); those are never parsed as conversation links.
