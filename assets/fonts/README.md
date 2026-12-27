# Bundled fonts

- Inter 4.1 static fonts, from the official release's `extras/ttf` folder:
  `Inter-Regular.ttf`, `Inter-Italic.ttf`, `Inter-Medium.ttf`,
  `Inter-SemiBold.ttf` and `Inter-Bold.ttf`.
- Unmodified; the SIL Open Font License 1.1 text is in `Inter-LICENSE.txt`.
  Copyright (c) 2016 The Inter Project Authors (https://github.com/rsms/inter).

Parla registers these at start-up so the default UI font (`Inter`) and its
design weights (400/500/600/700) render on a machine without Inter installed.
The visual test harness renders from the same bytes.

- JetBrains Mono 2.304 static fonts, from the official release's `fonts/ttf`
  folder: `JetBrainsMono-Regular.ttf`, `JetBrainsMono-Medium.ttf` and
  `JetBrainsMono-Bold.ttf`, unmodified (SIL OFL 1.1 text in
  `JetBrainsMono-OFL.txt`). The default code font: the desktop app registers
  them at start-up and the browser app loads Regular (`mise run web:build`
  lists it in the dist), so code text is monospace on a machine without it. A
  registered family hides an installed one, so the weights the UI uses are all
  here. The visual tests embed the same files.
