# Bundled test fonts

Test-only, never packaged. Noto Emoji is SIL OFL 1.1.

- `NotoEmoji-Regular-subset.ttf`: Noto Emoji (monochrome), instanced at weight 400 and cut
  down with `pyftsubset` to the emoji the visual suites draw (smileys, a few gestures,
  skin-tone swatches, lock, pencil, and the status presets' headphones, calendar, bus
  and palm tree). U+270E (the sidebar's draft mark) is mapped to the
  pencil glyph U+270F so it does not render as a missing-glyph box. Add code points here
  when a scenario needs more.
- JetBrains Mono Regular and Inter (Regular, Italic, Medium, SemiBold, Bold) come from `assets/fonts`,
  shared with the app; `themes::fonts` embeds Inter and this crate embeds JetBrains Mono from there.
