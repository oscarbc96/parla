# Sounds

Parla's sounds are synthesised from sines, pitch glides and decays by
`scripts/gen-sounds.ts`, so they are original work released under CC0 1.0.
None is recorded or sampled, and none copies another app's sound. Regenerate
them with `mise run assets:sounds`; the output is deterministic, and
`scripts/gen-sounds.test.ts` checks that the committed files match it, that
every sound has the same short-term loudness and that the set stays small. The
files are 16 kHz mono 16-bit PCM, compiled into the binary (`include_bytes!`),
not read from disk.

Notification sounds (under a second):

| File | Name | Sound |
| --- | --- | --- |
| `notify-subtle.wav` | Subtle | One soft tone (G5) |
| `notify-pop.wav` | Pop | A bubble: a quick downward glide |
| `notify-drop.wav` | Drop | A water drop: a quick upward glide |
| `notify-glass.wav` | Glass | A tap on thin glass (E6) |
| `notify-duet.wav` | Duet | Two mallet notes a fifth apart (A5, E6) |
| `notify-spark.wav` | Spark | A bright rising arpeggio (C6, E6, G6) |

Ringtones (one phrase and a rest, played in a loop while a call rings):

| File | Name | Sound |
| --- | --- | --- |
| `parla-chime.wav` | Chime | Two notes, E5 then A5 |
| `ring-marimba.wav` | Marimba | A pentatonic marimba phrase |
| `ring-pulse.wav` | Pulse | Two pairs of soft beeps |
| `ring-carillon.wav` | Carillon | Four descending bells |
