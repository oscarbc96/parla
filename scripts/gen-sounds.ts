// Generates Parla's sounds in assets/sounds: the notification sounds and the
// call ringtones, 16 kHz mono 16-bit PCM. Every sound is pure synthesis
// (sines, pitch sweeps and decays), so the files are original work released
// under CC0 1.0. Run through `mise run assets:sounds`; the output is
// deterministic. Each sound is normalised to the same short-term loudness.

const RATE = 16000;
/// Short-term loudness target (RMS of the loudest 100 ms window).
const TARGET_RMS = 0.16;
const PEAK_MAX = 0.89;

export type Kind = "notification" | "ringtone";

export interface Sound {
  id: string;
  kind: Kind;
  file: string;
  seconds: number;
  draw: (mix: Float64Array) => void;
}

interface Partial {
  /// Frequency multiple of the note.
  ratio: number;
  amp: number;
  /// Decay multiple of the note's decay (higher partials fade faster).
  decay: number;
}

const SINE: Partial[] = [{ ratio: 1, amp: 1, decay: 1 }];

/// Adds a note: partials with a linear attack and an exponential decay.
function note(
  mix: Float64Array,
  start: number,
  hz: number,
  opts: { amp?: number; attack?: number; decay: number; partials?: Partial[]; hold?: number },
) {
  const { amp = 1, attack = 0.005, decay, partials = SINE, hold = 0 } = opts;
  const from = Math.round(start * RATE);
  for (let i = from; i < mix.length; i++) {
    const t = (i - from) / RATE;
    const rise = Math.min(1, t / attack);
    let v = 0;
    for (const p of partials) {
      // A partial at or above the Nyquist limit would alias; leave it out.
      if (hz * p.ratio >= RATE * 0.45) continue;
      const env = Math.exp(-Math.max(0, t - hold) * decay * p.decay);
      v += p.amp * env * Math.sin(2 * Math.PI * hz * p.ratio * t);
    }
    mix[i] += amp * rise * v;
  }
}

/// Adds a sine whose pitch glides exponentially from `from` to `to` Hz over
/// `glide` seconds, then holds; the phase is accumulated so it stays smooth.
function sweep(
  mix: Float64Array,
  start: number,
  from: number,
  to: number,
  opts: { glide: number; decay: number; attack?: number; amp?: number },
) {
  const { glide, decay, attack = 0.002, amp = 1 } = opts;
  const at = Math.round(start * RATE);
  let phase = 0;
  for (let i = at; i < mix.length; i++) {
    const t = (i - at) / RATE;
    const k = Math.min(1, t / glide);
    const hz = from * Math.pow(to / from, k);
    phase += (2 * Math.PI * hz) / RATE;
    const env = Math.min(1, t / attack) * Math.exp(-t * decay);
    mix[i] += amp * env * (Math.sin(phase) + 0.12 * Math.sin(2 * phase));
  }
}

/// A struck bar: a bright attack that settles to the fundamental.
const MALLET: Partial[] = [
  { ratio: 1, amp: 1, decay: 1 },
  { ratio: 3.93, amp: 0.22, decay: 3.5 },
  { ratio: 9.2, amp: 0.05, decay: 8 },
];
/// Thin glass: inharmonic partials that ring apart.
const GLASS: Partial[] = [
  { ratio: 1, amp: 1, decay: 1 },
  { ratio: 2.32, amp: 0.45, decay: 1.6 },
  { ratio: 4.25, amp: 0.2, decay: 2.4 },
];
/// A small tower bell: hum, prime, minor third, fifth and nominal.
const BELL: Partial[] = [
  { ratio: 0.5, amp: 0.35, decay: 0.7 },
  { ratio: 1, amp: 1, decay: 1 },
  { ratio: 1.19, amp: 0.4, decay: 1.3 },
  { ratio: 1.5, amp: 0.25, decay: 1.6 },
  { ratio: 2, amp: 0.3, decay: 2 },
];
const SOFT: Partial[] = [
  { ratio: 1, amp: 1, decay: 1 },
  { ratio: 2, amp: 0.15, decay: 1.8 },
];

export const SOUNDS: Sound[] = [
  {
    // A single soft tone (G5).
    id: "subtle",
    kind: "notification",
    file: "notify-subtle.wav",
    seconds: 0.45,
    draw: (m) => note(m, 0, 783.99, { attack: 0.008, decay: 9, partials: SOFT }),
  },
  {
    // A bubble: a quick downward pitch glide.
    id: "pop",
    kind: "notification",
    file: "notify-pop.wav",
    seconds: 0.25,
    draw: (m) => sweep(m, 0, 900, 260, { glide: 0.06, decay: 26 }),
  },
  {
    // A water drop: a quick upward glide.
    id: "drop",
    kind: "notification",
    file: "notify-drop.wav",
    seconds: 0.3,
    draw: (m) => sweep(m, 0, 480, 1500, { glide: 0.07, decay: 17 }),
  },
  {
    // A tap on thin glass (E6).
    id: "glass",
    kind: "notification",
    file: "notify-glass.wav",
    seconds: 0.9,
    draw: (m) => note(m, 0, 1318.51, { attack: 0.002, decay: 5.5, partials: GLASS }),
  },
  {
    // Two mallet notes a fifth apart (A5, E6).
    id: "duet",
    kind: "notification",
    file: "notify-duet.wav",
    seconds: 0.75,
    draw: (m) => {
      note(m, 0, 880, { decay: 7, partials: MALLET });
      note(m, 0.14, 1318.51, { decay: 7, partials: MALLET });
    },
  },
  {
    // A bright rising arpeggio (C6, E6, G6).
    id: "spark",
    kind: "notification",
    file: "notify-spark.wav",
    seconds: 0.6,
    draw: (m) => {
      note(m, 0, 1046.5, { decay: 11, partials: SOFT, amp: 0.8 });
      note(m, 0.07, 1318.51, { decay: 11, partials: SOFT, amp: 0.8 });
      note(m, 0.14, 1567.98, { decay: 9, partials: SOFT, amp: 0.8 });
    },
  },
  {
    // The original ringtone: E5 then A5 with a soft decay.
    id: "parla-chime",
    kind: "ringtone",
    file: "parla-chime.wav",
    seconds: 1.4,
    draw: (m) => {
      const partials: Partial[] = [
        { ratio: 1, amp: 1, decay: 1 },
        { ratio: 2, amp: 0.3, decay: 1 },
      ];
      note(m, 0, 659.25, { attack: 0.01, decay: 4.5, partials });
      note(m, 0.32, 880, { attack: 0.01, decay: 4.5, partials });
    },
  },
  {
    // A pentatonic marimba phrase (D5 A5 F#5 A5 D6), then a rest.
    id: "marimba",
    kind: "ringtone",
    file: "ring-marimba.wav",
    seconds: 2.6,
    draw: (m) => {
      const phrase: [number, number][] = [
        [0, 587.33],
        [0.18, 880],
        [0.36, 739.99],
        [0.54, 880],
        [0.9, 1174.66],
      ];
      for (const [t, hz] of phrase) note(m, t, hz, { decay: 7, partials: MALLET });
    },
  },
  {
    // Two pairs of soft beeps (F5, A5), then a rest.
    id: "pulse",
    kind: "ringtone",
    file: "ring-pulse.wav",
    seconds: 2.4,
    draw: (m) => {
      for (const [t, hz] of [
        [0, 698.46],
        [0.22, 698.46],
        [0.6, 880],
        [0.82, 880],
      ] as [number, number][]) {
        note(m, t, hz, { attack: 0.01, hold: 0.09, decay: 40, partials: SOFT, amp: 0.8 });
      }
    },
  },
  {
    // Four descending bells (G5 E5 C5 G4).
    id: "carillon",
    kind: "ringtone",
    file: "ring-carillon.wav",
    seconds: 3.0,
    draw: (m) => {
      for (const [t, hz] of [
        [0, 783.99],
        [0.3, 659.25],
        [0.6, 523.25],
        [0.9, 392],
      ] as [number, number][]) {
        note(m, t, hz, { attack: 0.003, decay: 2.6, partials: BELL });
      }
    },
  },
];

/// RMS of the loudest 100 ms window.
export function loudness(pcm: Float64Array): number {
  const w = Math.round(RATE * 0.1);
  let best = 0;
  for (let at = 0; at + w <= pcm.length; at += Math.round(w / 4)) {
    let sum = 0;
    for (let i = at; i < at + w; i++) sum += pcm[i] * pcm[i];
    best = Math.max(best, Math.sqrt(sum / w));
  }
  return best;
}

/// Renders a sound to samples in [-1, 1]: drawn, faded out over its last
/// 30 ms, normalised to the loudness target and kept under the peak limit.
export function render(s: Sound): Float64Array {
  const n = Math.round(RATE * s.seconds);
  const mix = new Float64Array(n);
  s.draw(mix);
  const fade = Math.round(RATE * 0.03);
  for (let i = 0; i < fade; i++) mix[n - 1 - i] *= i / fade;
  let gain = TARGET_RMS / loudness(mix);
  let peak = 0;
  for (const v of mix) peak = Math.max(peak, Math.abs(v));
  gain = Math.min(gain, PEAK_MAX / peak);
  return mix.map((v) => v * gain);
}

/// A 16-bit mono PCM WAV file of `pcm`.
export function wav(pcm: Float64Array): Uint8Array {
  const n = pcm.length;
  const data = new Uint8Array(44 + n * 2);
  const view = new DataView(data.buffer);
  const ascii = (at: number, s: string) => {
    for (let i = 0; i < s.length; i++) data[at + i] = s.charCodeAt(i);
  };
  ascii(0, "RIFF");
  view.setUint32(4, 36 + n * 2, true);
  ascii(8, "WAVE");
  ascii(12, "fmt ");
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, 1, true);
  view.setUint32(24, RATE, true);
  view.setUint32(28, RATE * 2, true);
  view.setUint16(32, 2, true);
  view.setUint16(34, 16, true);
  ascii(36, "data");
  view.setUint32(40, n * 2, true);
  for (let i = 0; i < n; i++) view.setInt16(44 + i * 2, Math.round(pcm[i] * 32767), true);
  return data;
}

if (import.meta.main) {
  const dir = new URL("../assets/sounds/", import.meta.url).pathname;
  for (const s of SOUNDS) {
    const bytes = wav(render(s));
    await Bun.write(dir + s.file, bytes);
    console.log(`wrote ${s.file} (${bytes.length} bytes)`);
  }
}
