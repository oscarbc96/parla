//! Live composer formatting, GPUI-free: style spans over the composer text instead of
//! visible markers. Everything outside the text input still sees marker text (the message
//! markup), so [`serialize`] and [`parse`] convert between the two.

use std::borrow::Cow;
use std::ops::Range;

use domain::ComposedSpan;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StyleKind {
    Bold,
    Italic,
    Underline,
    Strike,
    Code,
    CodeBlock,
    Quote,
}

impl StyleKind {
    pub const ALL: [StyleKind; 7] = [
        StyleKind::Bold,
        StyleKind::Italic,
        StyleKind::Underline,
        StyleKind::Strike,
        StyleKind::Code,
        StyleKind::CodeBlock,
        StyleKind::Quote,
    ];

    pub const fn is_block(self) -> bool {
        matches!(self, StyleKind::CodeBlock | StyleKind::Quote)
    }
}

/// A set of kinds (the styles the next typed text gets).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StyleSet(u8);

impl StyleSet {
    pub const EMPTY: StyleSet = StyleSet(0);

    pub fn contains(self, k: StyleKind) -> bool {
        self.0 & (1 << k as u8) != 0
    }
    pub fn with(self, k: StyleKind) -> StyleSet {
        StyleSet(self.0 | (1 << k as u8))
    }
    pub fn without(self, k: StyleKind) -> StyleSet {
        StyleSet(self.0 & !(1 << k as u8))
    }
    pub fn toggled(self, k: StyleKind) -> StyleSet {
        StyleSet(self.0 ^ (1 << k as u8))
    }
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
    pub fn iter(self) -> impl Iterator<Item = StyleKind> {
        StyleKind::ALL
            .into_iter()
            .filter(move |k| self.contains(*k))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StyleSpan {
    pub range: Range<usize>,
    pub kind: StyleKind,
}

/// Style ranges per kind: sorted, non-overlapping, merged when touching. Different kinds
/// may overlap. Only the block kinds may hold an empty range (an empty quote line).
/// Block ranges cover whole lines (`line start..line end`, newlines between lines included).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Styles {
    by_kind: [Vec<Range<usize>>; 7],
    /// The fence language of a code block, by its start.
    langs: Vec<(usize, &'static str)>,
}

const INLINE_BESIDE_CODE: [StyleKind; 4] = [
    StyleKind::Bold,
    StyleKind::Italic,
    StyleKind::Underline,
    StyleKind::Strike,
];

/// Inserts `r`, merging every range it overlaps or touches.
fn add_range(v: &mut Vec<Range<usize>>, r: Range<usize>) {
    let lo = v.partition_point(|x| x.end < r.start);
    let hi = v.partition_point(|x| x.start <= r.end);
    if lo >= hi {
        v.insert(lo, r);
        return;
    }
    let (start, end) = (r.start.min(v[lo].start), r.end.max(v[hi - 1].end));
    v[lo] = start..end;
    v.drain(lo + 1..hi);
}

/// Cuts `r` out of the ranges. An empty `r` only drops an empty range at that offset.
fn remove_range(v: &mut Vec<Range<usize>>, r: Range<usize>) {
    if r.is_empty() {
        v.retain(|x| !(x.start == x.end && x.start == r.start));
        return;
    }
    let lo = v.partition_point(|x| x.end <= r.start);
    let hi = v.partition_point(|x| x.start < r.end);
    if lo >= hi {
        return;
    }
    let (first, last) = (v[lo].start, v[hi - 1].end);
    let left = (first < r.start).then_some(first..r.start);
    let right = (r.end < last).then_some(r.end..last);
    v.splice(lo..hi, left.into_iter().chain(right));
}

/// Merges ranges that overlap or touch (sorted by start).
fn merge_touching(v: &mut Vec<Range<usize>>) {
    merge_within(v, 0);
}

/// Merges ranges at most `gap` bytes apart (`1`: consecutive lines).
fn merge_within(v: &mut Vec<Range<usize>>, gap: usize) {
    let mut w = 0;
    for i in 1..v.len() {
        if v[i].start <= v[w].end + gap {
            v[w].end = v[w].end.max(v[i].end);
        } else {
            w += 1;
            v[w] = v[i].clone();
        }
    }
    if !v.is_empty() {
        v.truncate(w + 1);
    }
}

fn line_start(text: &str, i: usize) -> usize {
    text[..i].rfind('\n').map_or(0, |n| n + 1)
}

fn line_end(text: &str, i: usize) -> usize {
    text[i..].find('\n').map_or(text.len(), |n| i + n)
}

impl Styles {
    /// The heap memory the ranges take.
    pub(crate) fn bytes(&self) -> usize {
        let ranges: usize = self.by_kind.iter().map(Vec::len).sum();
        ranges * std::mem::size_of::<Range<usize>>() + std::mem::size_of_val(self.langs.as_slice())
    }

    pub fn is_empty(&self) -> bool {
        self.by_kind.iter().all(Vec::is_empty)
    }

    pub fn ranges(&self, kind: StyleKind) -> &[Range<usize>] {
        &self.by_kind[kind as usize]
    }

    /// The fence language of the code block starting at `start`.
    pub fn language(&self, start: usize) -> Option<&'static str> {
        self.langs.iter().find(|l| l.0 == start).map(|l| l.1)
    }

    pub fn set_language(&mut self, start: usize, id: Option<&'static str>) {
        self.langs.retain(|l| l.0 != start);
        self.langs.extend(id.map(|id| (start, id)));
    }

    pub fn iter(&self) -> impl Iterator<Item = StyleSpan> + '_ {
        StyleKind::ALL.into_iter().flat_map(move |kind| {
            self.ranges(kind).iter().map(move |r| StyleSpan {
                range: r.clone(),
                kind,
            })
        })
    }

    pub fn from_spans(spans: impl IntoIterator<Item = StyleSpan>) -> Styles {
        let mut s = Styles::default();
        for sp in spans {
            s.add(sp.range, sp.kind);
        }
        s
    }

    /// Adds `range` (empty ranges only for the block kinds).
    pub fn add(&mut self, range: Range<usize>, kind: StyleKind) {
        if range.is_empty() && !kind.is_block() {
            return;
        }
        add_range(&mut self.by_kind[kind as usize], range);
    }

    pub fn remove(&mut self, range: Range<usize>, kind: StyleKind) {
        remove_range(&mut self.by_kind[kind as usize], range);
    }

    /// Whether one range of `kind` contains all of `range`.
    pub fn covers(&self, range: &Range<usize>, kind: StyleKind) -> bool {
        let v = self.ranges(kind);
        let i = v.partition_point(|x| x.start <= range.start);
        i > 0 && v[i - 1].end >= range.end
    }

    /// Tracks the text edit "`range` replaced by `new_len` bytes": a deletion shrinks or
    /// drops ranges; an insertion strictly inside a range extends it (a kind not in
    /// `insert_with` splits the range around the new text instead), at a start edge
    /// shifts it and at an end edge extends only the kinds in `insert_with` (the block
    /// kinds always, so a newline keeps the quote). The new text then gets every kind in
    /// `insert_with`. Call [`normalize`](Self::normalize) afterwards.
    pub fn on_replace(&mut self, range: Range<usize>, new_len: usize, insert_with: StyleSet) {
        let (a, b) = (range.start, range.end);
        // Typing at a block's first byte keeps its start.
        for l in self.langs.iter_mut().filter(|l| l.0 > a) {
            l.0 = if l.0 >= b { l.0 - (b - a) + new_len } else { a };
        }
        for kind in StyleKind::ALL {
            let inc = new_len > 0 && insert_with.contains(kind);
            let v = &mut self.by_kind[kind as usize];
            if v.is_empty() && !inc {
                continue;
            }
            if b > a {
                delete_from(v, a, b, kind.is_block() && new_len > 0);
            }
            if new_len > 0 {
                if inc || kind.is_block() {
                    insert_into(v, a, new_len, kind.is_block() || inc);
                } else {
                    // Plain text typed inside an inline range does not join it.
                    insert_splitting(v, a, new_len);
                }
                if inc {
                    add_range(v, a..a + new_len);
                }
            }
        }
    }

    /// Re-establishes the invariants after edits: block ranges cover whole lines (quote
    /// lines on consecutive lines are one range), code
    /// holds no other inline style, a code block holds no style but its own.
    pub fn normalize(&mut self, text: &str) {
        for kind in [StyleKind::CodeBlock, StyleKind::Quote] {
            let v = &mut self.by_kind[kind as usize];
            // An empty block line whose newline was deleted is now glued to the text
            // before it: its range goes, instead of growing onto that line.
            v.retain(|r| {
                !(r.start == r.end
                    && r.start > 0
                    && r.start <= text.len()
                    && text.as_bytes()[r.start - 1] != b'\n')
            });
            for r in v.iter_mut() {
                r.start = line_start(text, r.start.min(text.len()));
                r.end = block_end(text, r.end.min(text.len()));
            }
            merge_within(v, usize::from(kind == StyleKind::Quote));
        }
        let blocks = std::mem::take(&mut self.by_kind[StyleKind::CodeBlock as usize]);
        for r in &blocks {
            for k in INLINE_BESIDE_CODE
                .into_iter()
                .chain([StyleKind::Code, StyleKind::Quote])
            {
                self.remove(r.clone(), k);
            }
        }
        self.langs.retain_mut(|l| {
            l.0 = line_start(text, l.0.min(text.len()));
            blocks.iter().any(|r| r.start == l.0)
        });
        self.langs.dedup_by_key(|l| l.0);
        self.by_kind[StyleKind::CodeBlock as usize] = blocks;
        let codes = std::mem::take(&mut self.by_kind[StyleKind::Code as usize]);
        for r in &codes {
            for k in INLINE_BESIDE_CODE {
                self.remove(r.clone(), k);
            }
        }
        self.by_kind[StyleKind::Code as usize] = codes;
    }

    /// The styles of `range` alone, shifted to start at 0 (for copying).
    pub fn slice(&self, range: Range<usize>) -> Styles {
        let mut out = Styles::default();
        for sp in self.iter() {
            let (s, e) = (sp.range.start.max(range.start), sp.range.end.min(range.end));
            let hit = if sp.range.is_empty() {
                range.start <= sp.range.start && sp.range.start <= range.end
            } else {
                s < e
            };
            if hit {
                let (s, e) = (s.min(e) - range.start, e.max(s) - range.start);
                out.add(s..e, sp.kind);
                if sp.kind == StyleKind::CodeBlock {
                    out.set_language(s, self.language(sp.range.start));
                }
            }
        }
        out
    }
}

/// The end of a block range: its line's end, unless it sits right after a newline in
/// front of a non-empty line (a stray newline: drop it).
fn block_end(text: &str, end: usize) -> usize {
    if end > 0
        && text.as_bytes()[end - 1] == b'\n'
        && end < text.len()
        && text.as_bytes()[end] != b'\n'
    {
        end - 1
    } else {
        line_end(text, end)
    }
}

fn delete_from(v: &mut Vec<Range<usize>>, a: usize, b: usize, keep_collapsed: bool) {
    let cut = |x: usize| {
        if x <= a {
            x
        } else if x < b {
            a
        } else {
            x - (b - a)
        }
    };
    v.retain_mut(|r| {
        let was_empty = r.start == r.end;
        let inside = a < r.start && r.start < b;
        r.start = cut(r.start);
        r.end = cut(r.end);
        r.start < r.end || (r.start == a && keep_collapsed) || (was_empty && !inside)
    });
    merge_touching(v);
}

/// Inserts `n` bytes at `p` for a kind the new text does not get: ranges before or at `p`
/// stay, ranges after shift, a range holding `p` strictly inside is split around the text.
fn insert_splitting(v: &mut Vec<Range<usize>>, p: usize, n: usize) {
    let mut out = Vec::with_capacity(v.len() + 1);
    for r in v.drain(..) {
        if r.start < p && p < r.end {
            out.push(r.start..p);
            out.push(p + n..r.end + n);
        } else if p <= r.start {
            out.push(r.start + n..r.end + n);
        } else {
            out.push(r);
        }
    }
    *v = out;
}

fn insert_into(v: &mut [Range<usize>], p: usize, n: usize, extend_at_end: bool) {
    for r in v {
        if p > r.end {
            continue;
        }
        if p == r.end {
            if extend_at_end {
                r.end += n;
            }
        } else if p > r.start {
            r.end += n;
        } else {
            r.start += n;
            r.end += n;
        }
    }
}

pub enum Toggled {
    /// A caret: the styles the next typed text gets. The spans are untouched.
    Pending(StyleSet),
    /// A selection (snapped out to mentions, whole lines for the block kinds) was toggled.
    Applied(Range<usize>),
}

/// Toggles `kind` on `sel`: removed where the whole selection has it, added otherwise.
/// Mentions and emoji (`spans`) are never split. With a caret an inline kind only flips
/// in `pending`; a block kind toggles the caret's line.
pub fn toggle(
    styles: &mut Styles,
    text: &str,
    spans: &[ComposedSpan],
    sel: Range<usize>,
    pending: StyleSet,
    kind: StyleKind,
) -> Toggled {
    if sel.is_empty() && !kind.is_block() {
        return Toggled::Pending(pending.toggled(kind));
    }
    let mut r = snap_out(spans, sel);
    if kind.is_block() {
        let end = if r.end > r.start && text.as_bytes()[r.end - 1] == b'\n' {
            r.end - 1
        } else {
            r.end
        };
        r = line_start(text, r.start)..line_end(text, end);
    }
    if styles.covers(&r, kind) {
        remove_toggled(styles, text, &r, kind);
    } else {
        styles.add(r.clone(), kind);
    }
    styles.normalize(text);
    Toggled::Applied(r)
}

fn snap_out(spans: &[ComposedSpan], r: Range<usize>) -> Range<usize> {
    let (mut s, mut e) = (r.start, r.end);
    for sp in spans {
        if sp.range.start < r.start && r.start < sp.range.end {
            s = sp.range.start;
        }
        if sp.range.start < r.end && r.end < sp.range.end {
            e = sp.range.end;
        }
    }
    s..e
}

/// Removes `kind` over `r`; a block kind takes the newlines around the lines with it so
/// the neighbouring lines keep clean ends.
fn remove_toggled(styles: &mut Styles, text: &str, r: &Range<usize>, kind: StyleKind) {
    let mut cut = r.clone();
    if kind.is_block() {
        if cut.start > 0 && styles.covers(&(cut.start - 1..cut.start), kind) {
            cut.start -= 1;
        }
        if cut.end < text.len() && styles.covers(&(cut.end..cut.end + 1), kind) {
            cut.end += 1;
        }
    }
    styles.remove(cut, kind);
}

/// The block kind (quote first) holding the line at `caret` when the caret is at that
/// line's start: what Backspace there removes before it deletes any text.
pub fn block_at_line_start(styles: &Styles, text: &str, caret: usize) -> Option<StyleKind> {
    if caret > text.len() || line_start(text, caret) != caret {
        return None;
    }
    let line = caret..line_end(text, caret);
    [StyleKind::Quote, StyleKind::CodeBlock]
        .into_iter()
        .find(|k| styles.covers(&line, *k))
}

/// Whether the line at `caret` is empty and quoted (Enter there ends the quote).
pub fn is_empty_quote_line(styles: &Styles, text: &str, caret: usize) -> bool {
    caret <= text.len()
        && line_start(text, caret) == line_end(text, caret)
        && styles.covers(&(caret..caret), StyleKind::Quote)
}

/// Removes the block kind from the line at `caret` only; its neighbours keep it.
pub fn unstyle_line(styles: &mut Styles, text: &str, caret: usize, kind: StyleKind) {
    let line = line_start(text, caret)..line_end(text, caret);
    remove_toggled(styles, text, &line, kind);
    styles.normalize(text);
}

/// The inline styles of the char before `caret` (none at a line start): what typing at
/// a caret that was moved there continues with.
pub fn pending_at(styles: &Styles, text: &str, caret: usize) -> StyleSet {
    let Some(c) = text[..caret].chars().next_back().filter(|c| *c != '\n') else {
        return StyleSet::EMPTY;
    };
    let r = caret - c.len_utf8()..caret;
    StyleKind::ALL
        .into_iter()
        .filter(|k| !k.is_block() && styles.covers(&r, *k))
        .fold(StyleSet::EMPTY, StyleSet::with)
}

/// The marker text of each style. Underline is the neutral `domain::UNDERLINE_MARK`
/// control character, which encoders without an underline strip.
pub struct Markers {
    pub bold: &'static str,
    pub italic: &'static str,
    pub strike: &'static str,
    pub code: &'static str,
    pub underline: Option<&'static str>,
}

pub const MARKUP: Markers = Markers {
    bold: "*",
    italic: "_",
    strike: "~",
    code: "`",
    underline: Some(domain::UNDERLINE_MARK),
};

const QUOTE_PREFIX: &str = "> ";
const FENCE: &str = "```";

struct Insert {
    pos: usize,
    class: u8,
    len_key: usize,
    kind_key: u8,
    text: Cow<'static, str>,
}

fn marker(m: &Markers, kind: StyleKind) -> Option<&'static str> {
    match kind {
        StyleKind::Bold => Some(m.bold),
        StyleKind::Italic => Some(m.italic),
        StyleKind::Strike => Some(m.strike),
        StyleKind::Code => Some(m.code),
        StyleKind::Underline => m.underline,
        _ => None,
    }
}

pub fn serialize(
    text: &str,
    styles: &Styles,
    spans: &[ComposedSpan],
) -> (String, Vec<ComposedSpan>) {
    serialize_with(&MARKUP, text, styles, spans)
}

/// Marker placement here must stay in step with the provider's edit text
/// renderer (`edit_text.rs` in the provider's markup crate), which rebuilds
/// the same canonical form from a message's blocks: the composer only accepts
/// markers when `serialize(parse(text)) == text`. Change one, change both.
pub fn serialize_with(
    m: &Markers,
    text: &str,
    styles: &Styles,
    spans: &[ComposedSpan],
) -> (String, Vec<ComposedSpan>) {
    let mut ins: Vec<Insert> = Vec::new();
    // Inline segments, one per line of each range.
    let mut segs: Vec<(usize, usize, StyleKind)> = Vec::new();
    for kind in StyleKind::ALL {
        if marker(m, kind).is_none() {
            continue;
        }
        for r in styles.ranges(kind) {
            let mut off = r.start;
            for seg in text[r.start..r.end].split('\n') {
                segs.push((off, off + seg.len(), kind));
                off += seg.len() + 1;
            }
        }
    }
    let key = |x: &(usize, usize, StyleKind)| (x.0, std::cmp::Reverse(x.1), x.2 as u8);
    segs.sort_by_key(key);
    // Markers must nest: a segment that crosses the end of the one it sits in is split there.
    let mut open_ends: Vec<usize> = Vec::new();
    let mut i = 0;
    while i < segs.len() {
        let (s, mut e, kind) = segs[i];
        i += 1;
        while open_ends.last().is_some_and(|t| *t <= s) {
            open_ends.pop();
        }
        if let Some(&top) = open_ends.last()
            && top < e
        {
            let rest = (top, e, kind);
            let at = i + segs[i..].partition_point(|x| key(x) < key(&rest));
            segs.insert(at, rest);
            e = top;
        }
        let seg = &text[s..e];
        let lead = seg.len() - seg.trim_start().len();
        let trail = seg.len() - seg.trim_end().len();
        let (s, e) = (s + lead, e.saturating_sub(trail));
        if s >= e || styles.covers(&(s..e), StyleKind::CodeBlock) {
            continue;
        }
        let Some(mk) = marker(m, kind) else { continue };
        open_ends.push(e);
        let kk = kind as u8;
        ins.push(Insert {
            pos: s,
            class: 2,
            len_key: usize::MAX - (e - s),
            kind_key: kk,
            text: mk.into(),
        });
        ins.push(Insert {
            pos: e,
            class: 1,
            len_key: e - s,
            kind_key: u8::MAX - kk,
            text: mk.into(),
        });
    }
    for r in styles.ranges(StyleKind::CodeBlock) {
        let text = match styles.language(r.start) {
            Some(id) => Cow::Owned(format!("```{id}\n")),
            None => Cow::Borrowed("```\n"),
        };
        ins.push(Insert {
            pos: r.start,
            class: 0,
            len_key: 0,
            kind_key: 0,
            text,
        });
        ins.push(Insert {
            pos: r.end,
            class: 3,
            len_key: 0,
            kind_key: 0,
            text: "\n```".into(),
        });
    }
    // An empty first or last line of a quote has no prefix: it would send a stray `>`.
    for r in styles.ranges(StyleKind::Quote) {
        let mut ls = r.start;
        for line in text[r.start..r.end].split('\n') {
            let le = ls + line.len();
            let edge_blank = line.is_empty() && (ls == r.start || le == r.end);
            if !edge_blank && !styles.covers(&(ls..le), StyleKind::CodeBlock) {
                ins.push(Insert {
                    pos: ls,
                    class: 0,
                    len_key: 0,
                    kind_key: 1,
                    text: QUOTE_PREFIX.into(),
                });
            }
            ls = le + 1;
        }
    }
    ins.sort_by_key(|i| (i.pos, i.class, i.len_key, i.kind_key));
    let mut out =
        String::with_capacity(text.len() + ins.iter().map(|i| i.text.len()).sum::<usize>());
    let mut at = 0;
    let mut spans_out = spans.to_vec();
    for i in &ins {
        out.push_str(&text[at..i.pos]);
        out.push_str(&i.text);
        at = i.pos;
        for (sp, orig) in spans_out.iter_mut().zip(spans) {
            if orig.range.start >= i.pos {
                sp.range.start += i.text.len();
            }
            if orig.range.end > i.pos {
                sp.range.end += i.text.len();
            }
        }
    }
    out.push_str(&text[at..]);
    (out, spans_out)
}

/// The text of `range` with its markers, for copying.
pub fn serialize_range(
    text: &str,
    styles: &Styles,
    spans: &[ComposedSpan],
    range: Range<usize>,
) -> (String, Vec<ComposedSpan>) {
    let inside: Vec<ComposedSpan> = spans
        .iter()
        .filter(|s| range.start <= s.range.start && s.range.end <= range.end)
        .map(|s| ComposedSpan {
            range: s.range.start - range.start..s.range.end - range.start,
            inline: s.inline.clone(),
        })
        .collect();
    serialize(&text[range.clone()], &styles.slice(range), &inside)
}

// ---- parse ----

fn is_open_marker(c: u8) -> Option<StyleKind> {
    match c {
        b'*' => Some(StyleKind::Bold),
        b'_' => Some(StyleKind::Italic),
        b'~' => Some(StyleKind::Strike),
        b'`' => Some(StyleKind::Code),
        UNDERLINE_BYTE => Some(StyleKind::Underline),
        _ => None,
    }
}

/// The underline marker is a control byte, so it opens and closes inside words too.
const UNDERLINE_BYTE: u8 = 2;

fn span_at(spans: &[ComposedSpan], i: usize) -> Option<&ComposedSpan> {
    spans.iter().find(|s| s.range.start <= i && i < s.range.end)
}

fn hits_span(spans: &[ComposedSpan], r: Range<usize>) -> bool {
    spans
        .iter()
        .any(|s| s.range.start < r.end && r.start < s.range.end)
}

/// Can a pair open at `i` (the marker byte `m`) inside the region `s..e` of `text`?
fn opens(text: &str, s: usize, e: usize, i: usize, m: u8) -> bool {
    let prev_ok = i == s
        || m == UNDERLINE_BYTE
        || text[..i]
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_alphanumeric());
    let next_ok = i + 1 < e
        && text[i + 1..e]
            .chars()
            .next()
            .is_some_and(|c| !c.is_whitespace() && c != m as char);
    prev_ok && next_ok
}

/// Can a pair close at `k` (after its opener at `i`) inside the region `..e`?
fn closes(text: &str, e: usize, i: usize, k: usize, m: u8) -> bool {
    if k < i + 2 {
        return false;
    }
    let prev_ok = text[..k]
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_whitespace() && c != m as char);
    let next_ok = k + 1 >= e
        || m == UNDERLINE_BYTE
        || text[k + 1..e]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric());
    prev_ok && next_ok
}

struct Parser<'a> {
    text: &'a str,
    spans: &'a [ComposedSpan],
    /// Start offsets of the lines that stay literal (they did not round trip), sorted.
    literal: &'a [usize],
    removals: Vec<Range<usize>>,
    adds: Vec<(Range<usize>, StyleKind)>,
    /// Fence languages, by the block's start.
    langs: Vec<(usize, &'static str)>,
}

impl<'a> Parser<'a> {
    /// The closer of the pair opened at `i` in the region `..e`, skipping mentions and
    /// whole code runs (their markers are not ours).
    fn find_closer(&self, e: usize, i: usize, m: u8) -> Option<usize> {
        let b = self.text.as_bytes();
        let mut k = i + 1;
        while k < e {
            if let Some(sp) = span_at(self.spans, k) {
                k = sp.range.end;
                continue;
            }
            if b[k] == m && closes(self.text, e, i, k, m) {
                return Some(k);
            }
            if b[k] == b'`'
                && m != b'`'
                && opens(self.text, i + 1, e, k, b'`')
                && let Some(c) = self.find_closer(e, k, b'`')
            {
                k = c + 1;
                continue;
            }
            k += 1;
        }
        None
    }

    fn inline(&mut self, s: usize, e: usize) {
        let b = self.text.as_bytes();
        let mut i = s;
        while i < e {
            if let Some(sp) = span_at(self.spans, i) {
                i = sp.range.end;
                continue;
            }
            if let Some(kind) = is_open_marker(b[i])
                && opens(self.text, s, e, i, b[i])
                && let Some(k) = self.find_closer(e, i, b[i])
            {
                self.removals.push(i..i + 1);
                self.removals.push(k..k + 1);
                self.adds.push((i + 1..k, kind));
                if kind != StyleKind::Code {
                    self.inline(i + 1, k);
                }
                i = k + 1;
                continue;
            }
            i += 1;
        }
    }

    /// What follows the backticks, when `line` opens a fence.
    fn fence_tag(&self, line: &(usize, usize)) -> Option<&'a str> {
        let tag = self.text[line.0..line.1].strip_prefix(FENCE)?;
        (!hits_span(self.spans, line.0..line.1) && self.literal.binary_search(&line.0).is_err())
            .then_some(tag)
    }

    fn is_fence(&self, line: &(usize, usize)) -> bool {
        self.fence_tag(line) == Some("")
    }
}

/// The inverse of [`serialize`]: loads marker text as plain text plus style ranges
/// (message markup rules; what does not match stays literal). Loading then serialising never
/// changes the text: a line that would not come back identical stays literal (the other
/// lines keep their styles), and the whole text when even that does not help.
pub fn parse(text: &str, spans: &[ComposedSpan]) -> (String, Styles, Vec<ComposedSpan>) {
    // Sorted start offsets of the literal lines.
    let mut literal: Vec<usize> = Vec::new();
    loop {
        let (out, styles, sp) = parse_raw(text, spans, &literal);
        let (back, back_sp) = serialize(&out, &styles, &sp);
        if back == text && back_sp == spans {
            return (out, styles, sp);
        }
        let before = literal.len();
        if back != text {
            literal.extend(failing_lines(text, &back));
            literal.sort_unstable();
            literal.dedup();
        }
        if back == text || literal.len() == before {
            return (text.to_string(), Styles::default(), spans.to_vec());
        }
    }
}

/// The start offsets of the source lines that did not come back as they were: every
/// differing line when both texts have the same number of lines, otherwise the line of
/// the first difference (everything before it is the same in both texts).
fn failing_lines(text: &str, back: &str) -> Vec<usize> {
    if text.split('\n').count() == back.split('\n').count() {
        let mut ls = 0;
        let mut bad = Vec::new();
        for (a, b) in text.split('\n').zip(back.split('\n')) {
            if a != b {
                bad.push(ls);
            }
            ls += a.len() + 1;
        }
        if !bad.is_empty() {
            return bad;
        }
    }
    let at = text
        .bytes()
        .zip(back.bytes())
        .take_while(|(a, b)| a == b)
        .count()
        .min(text.len());
    vec![line_start(text, at)]
}

fn parse_raw(
    text: &str,
    spans: &[ComposedSpan],
    literal: &[usize],
) -> (String, Styles, Vec<ComposedSpan>) {
    let mut p = Parser {
        text,
        spans,
        literal,
        removals: Vec::new(),
        adds: Vec::new(),
        langs: Vec::new(),
    };
    let mut lines: Vec<(usize, usize)> = Vec::new();
    let mut ls = 0;
    for l in text.split('\n') {
        lines.push((ls, ls + l.len()));
        ls += l.len() + 1;
    }
    let mut run: Option<(usize, usize)> = None;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        // A tag is taken only as written, so loading never changes the text.
        let tag = p
            .fence_tag(&line)
            .filter(|tag| tag.is_empty() || domain::code_fence::language_id(tag) == Some(*tag));
        let block_end = match tag {
            Some(_) => (i + 2..lines.len()).find(|j| p.is_fence(&lines[*j])),
            None => None,
        };
        if let Some(j) = block_end {
            flush_run(&mut p, &mut run);
            p.removals.push(line.0..line.1 + 1);
            p.removals.push(lines[j].0 - 1..lines[j].1);
            p.adds
                .push((lines[i + 1].0..lines[j - 1].1, StyleKind::CodeBlock));
            if let Some(id) = tag.and_then(domain::code_fence::language_id) {
                p.langs.push((lines[i + 1].0, id));
            }
            i = j + 1;
            continue;
        }
        if p.literal.binary_search(&line.0).is_ok() {
            flush_run(&mut p, &mut run);
            i += 1;
            continue;
        }
        let quoted =
            text[line.0..line.1].starts_with(QUOTE_PREFIX) && !hits_span(spans, line.0..line.0 + 2);
        let start = if quoted {
            p.removals.push(line.0..line.0 + 2);
            run = Some((run.map_or(line.0, |r| r.0), line.1));
            line.0 + 2
        } else {
            flush_run(&mut p, &mut run);
            line.0
        };
        p.inline(start, line.1);
        i += 1;
    }
    flush_run(&mut p, &mut run);
    p.removals.sort_by_key(|r| r.start);
    // Removed bytes before each removal, so a map is one binary search.
    let mut before = Vec::with_capacity(p.removals.len());
    let mut total = 0;
    for r in &p.removals {
        before.push(total);
        total += r.len();
    }
    let map = |x: usize| {
        let i = p.removals.partition_point(|r| r.end <= x);
        let part = p.removals.get(i).map_or(0, |r| x.saturating_sub(r.start));
        x - before.get(i).copied().unwrap_or(total) - part
    };
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for r in &p.removals {
        out.push_str(&text[at..r.start]);
        at = r.end;
    }
    out.push_str(&text[at..]);
    let mut styles = Styles::default();
    for (r, kind) in &p.adds {
        styles.add(map(r.start)..map(r.end), *kind);
    }
    for (start, id) in &p.langs {
        styles.set_language(map(*start), Some(id));
    }
    let sp = spans
        .iter()
        .map(|s| ComposedSpan {
            range: map(s.range.start)..map(s.range.end),
            inline: s.inline.clone(),
        })
        .collect();
    (out, styles, sp)
}

fn flush_run(p: &mut Parser, run: &mut Option<(usize, usize)>) {
    if let Some((s, e)) = run.take() {
        p.adds.push((s..e, StyleKind::Quote));
    }
}

// ---- live conversions ----

/// One text edit of a [`Conversion`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    pub range: Range<usize>,
    pub replacement: &'static str,
}

/// What a typed marker turns into: edits (descending offsets, apply in order), then the
/// style ranges to remove and add (offsets after the edits), and the caret after.
/// The caller records an undo step first so undo restores the raw markers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conversion {
    pub edits: Vec<TextEdit>,
    pub remove_styles: Vec<StyleSpan>,
    pub add_styles: Vec<StyleSpan>,
    /// The fence language of a new code block, by its start.
    pub language: Option<(usize, &'static str)>,
    pub caret: usize,
}

impl Conversion {
    pub fn apply(&self, text: &mut String, styles: &mut Styles, spans: &mut [ComposedSpan]) {
        for e in &self.edits {
            text.replace_range(e.range.clone(), e.replacement);
            let new_len = e.replacement.len();
            styles.on_replace(e.range.clone(), new_len, StyleSet::EMPTY);
            for sp in spans.iter_mut().filter(|s| s.range.start >= e.range.end) {
                sp.range.start = sp.range.start - e.range.len() + new_len;
                sp.range.end = sp.range.end - e.range.len() + new_len;
            }
        }
        for s in &self.remove_styles {
            styles.remove(s.range.clone(), s.kind);
        }
        for s in &self.add_styles {
            styles.add(s.range.clone(), s.kind);
        }
        if let Some((start, id)) = self.language {
            styles.set_language(start, Some(id));
        }
        styles.normalize(text);
    }
}

/// Called after a char was typed (`caret` is after it): whether it completes a marker
/// that should turn into style. See [`Conversion`].
pub fn detect_conversion(
    text: &str,
    caret: usize,
    styles: &Styles,
    spans: &[ComposedSpan],
) -> Option<Conversion> {
    let typed = text[..caret].chars().next_back()?;
    match typed {
        '\n' => fence_conversion(text, caret, styles, spans),
        ' ' => quote_conversion(text, caret, styles, spans),
        '*' | '_' | '~' | '`' => inline_conversion(text, caret, typed as u8, styles, spans),
        _ => None,
    }
}

fn inline_conversion(
    text: &str,
    caret: usize,
    m: u8,
    styles: &Styles,
    spans: &[ComposedSpan],
) -> Option<Conversion> {
    let close = caret - 1;
    let (ls, le) = (line_start(text, close), line_end(text, close));
    let raw = |r: Range<usize>| {
        styles.covers(&r, StyleKind::Code) || styles.covers(&r, StyleKind::CodeBlock)
    };
    if raw(close..caret)
        || styles.covers(&(ls..le), StyleKind::CodeBlock)
        || hits_span(spans, close..caret)
    {
        return None;
    }
    let b = text.as_bytes();
    let opener = (ls..close.saturating_sub(1)).rev().find(|&i| {
        b[i] == m
            && !hits_span(spans, i..i + 1)
            && !raw(i..i + 1)
            && opens(text, ls, close, i, m)
            && closes(text, le, i, close, m)
    })?;
    let kind = match m {
        b'*' => StyleKind::Bold,
        b'_' => StyleKind::Italic,
        b'~' => StyleKind::Strike,
        _ => StyleKind::Code,
    };
    Some(Conversion {
        edits: vec![
            TextEdit {
                range: close..caret,
                replacement: "",
            },
            TextEdit {
                range: opener..opener + 1,
                replacement: "",
            },
        ],
        remove_styles: Vec::new(),
        add_styles: vec![StyleSpan {
            range: opener..close - 1,
            kind,
        }],
        language: None,
        caret: caret - 2,
    })
}

fn quote_conversion(
    text: &str,
    caret: usize,
    styles: &Styles,
    spans: &[ComposedSpan],
) -> Option<Conversion> {
    let ls = line_start(text, caret);
    let le = line_end(text, caret);
    let line = ls..le;
    if &text[line.clone()] != QUOTE_PREFIX
        || le != caret
        || hits_span(spans, line.clone())
        || styles.covers(&line, StyleKind::Quote)
        || styles.covers(&line, StyleKind::CodeBlock)
    {
        return None;
    }
    Some(Conversion {
        edits: vec![TextEdit {
            range: ls..le,
            replacement: "",
        }],
        remove_styles: Vec::new(),
        add_styles: vec![StyleSpan {
            range: ls..ls,
            kind: StyleKind::Quote,
        }],
        language: None,
        caret: ls,
    })
}

fn fence_conversion(
    text: &str,
    caret: usize,
    styles: &Styles,
    spans: &[ComposedSpan],
) -> Option<Conversion> {
    let ple = caret - 1;
    let pls = line_start(text, ple);
    let fence = pls..ple;
    let tag = text[fence.clone()].strip_prefix(FENCE)?;
    let language = domain::code_fence::language_id(tag);
    if !(tag.is_empty() || language.is_some()) || hits_span(spans, fence.clone()) {
        return None;
    }
    let removed = caret - pls;
    let edit = TextEdit {
        range: pls..caret,
        replacement: "",
    };
    if let Some(block) = styles
        .ranges(StyleKind::CodeBlock)
        .iter()
        .find(|r| r.start <= pls && ple <= r.end)
    {
        let from = if pls > block.start { pls - 1 } else { pls };
        return Some(Conversion {
            edits: vec![edit],
            remove_styles: vec![StyleSpan {
                range: from..block.end - removed.min(block.end),
                kind: StyleKind::CodeBlock,
            }],
            add_styles: Vec::new(),
            language: None,
            caret: pls,
        });
    }
    if styles.covers(&fence, StyleKind::Quote) {
        return None;
    }
    let rest_end = line_end(text, caret) - removed;
    Some(Conversion {
        edits: vec![edit],
        remove_styles: Vec::new(),
        add_styles: vec![StyleSpan {
            range: pls..rest_end,
            kind: StyleKind::CodeBlock,
        }],
        language: language.map(|id| (pls, id)),
        caret: pls,
    })
}

#[cfg(test)]
mod tests;
