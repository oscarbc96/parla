//! Finding a person by anything known about them: names, title, status, email,
//! phone, pronouns, custom profile fields and id. Case and accents do not
//! matter, and the words of a query may come in any order and match different
//! fields.

use crate::model::Member;
use crate::people::Profile;
use crate::search_query::fold_diacritics;
use crate::sidebar::best_name;
use crate::state::WorkspaceState;

/// How well a person matches, best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PersonTier {
    /// The query is one of the names.
    Exact,
    /// A name starts with the query.
    NamePrefix,
    /// Every query word starts a word of a name.
    WordPrefix,
    /// Every query word is somewhere in what is known.
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PersonHit<'a> {
    pub tier: PersonTier,
    /// The text that matched, when it is not the name shown.
    pub field: Option<&'a str>,
}

/// The lines of [`person_text`] that hold a name: shown, full, username.
const NAMES: usize = 3;

/// Fewest digits that search a phone number whatever its spacing.
const PHONE_DIGITS: usize = 4;

/// What [`PersonQuery::find`] searches, one value per line: the name shown,
/// the full name, the username, the other fields, and the id last. `profile`
/// adds what an already loaded profile knows; an expired status is left out.
pub fn person_text(m: &Member, profile: Option<&Profile>, now: i64) -> String {
    let mut out = String::with_capacity(64);
    let mut line = |s: &str| {
        for (i, w) in s.split_whitespace().enumerate() {
            if i > 0 {
                out.push(' ');
            }
            out.push_str(w);
        }
        out.push('\n');
    };
    line(best_name(m).as_deref().unwrap_or_default());
    line(&m.real_name);
    line(&m.handle);
    if let Some(t) = &m.title {
        line(t);
    }
    if let Some(s) = &m.status
        && s.expires.is_none_or(|at| at > now)
        && !s.text.is_empty()
    {
        line(&s.text);
    }
    m.details.iter().flat_map(|d| d.lines()).for_each(&mut line);
    if let Some(p) = profile {
        [&p.title, &p.pronouns, &p.email, &p.phone]
            .into_iter()
            .flatten()
            .chain(p.fields.iter().map(|f| &f.value))
            .for_each(|v| line(v));
    }
    out.push_str(&m.id.0);
    out
}

/// Someone the provider's search `found`, as `state` knows them when it does:
/// a search answer says less than the directory (it may lack the flags, title
/// or username). `None` for a deactivated person.
pub fn found_person(state: &WorkspaceState, found: &Member) -> Option<Member> {
    let mut m = state.members.get(&found.id).unwrap_or(found).clone();
    // Not persisted, so the known person may lack what the answer has.
    if m.details.is_none() {
        m.details = found.details.clone();
    }
    (!m.deleted).then_some(m)
}

#[cfg(feature = "test-support")]
thread_local! {
    static TRIED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many people this thread's queries have been tried on, so a test can
/// bound the work of one keystroke without timing it.
#[cfg(feature = "test-support")]
pub fn people_tried() -> u64 {
    TRIED.get()
}

/// A people query, ready to be tried on many people.
#[derive(Clone, Debug, Default)]
pub struct PersonQuery {
    text: String,
    words: Vec<String>,
    /// The digits of a query that reads as a phone number.
    phone: Option<String>,
    /// The person being tried, folded; kept so a search allocates once.
    folded: String,
}

impl PersonQuery {
    /// A leading `@` is ignored.
    pub fn new(query: &str) -> Self {
        let mut folded = String::new();
        fold_into(&mut folded, query.trim().trim_start_matches('@'));
        let words: Vec<String> = folded.split_whitespace().map(str::to_string).collect();
        let digits: String = folded.chars().filter(char::is_ascii_digit).collect();
        let phone = (digits.len() >= PHONE_DIGITS
            && folded
                .chars()
                .all(|c| c.is_ascii_digit() || " +-().".contains(c)))
        .then_some(digits);
        Self {
            text: words.join(" "),
            words,
            phone,
            folded: String::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// Whether the person described by `text` ([`person_text`]) matches. An
    /// empty query matches nobody.
    pub fn find<'a>(&mut self, text: &'a str) -> Option<PersonHit<'a>> {
        if self.is_empty() {
            return None;
        }
        #[cfg(feature = "test-support")]
        TRIED.set(TRIED.get() + 1);
        fold_into(&mut self.folded, text);
        let (fields, id) = self.folded.rsplit_once('\n')?;
        let shown = fields.lines().next().unwrap_or_default();
        let hit = |tier, line: Option<usize>| {
            let field = line
                .filter(|&i| fields.lines().nth(i) != Some(shown))
                .and_then(|i| text.lines().nth(i));
            Some(PersonHit { tier, field })
        };
        let name = |f: &dyn Fn(&str) -> bool| fields.lines().take(NAMES).position(f);
        if let Some(i) = name(&|n| n == self.text) {
            return hit(PersonTier::Exact, Some(i));
        }
        if let Some(i) = name(&|n| n.starts_with(&self.text)) {
            return hit(PersonTier::NamePrefix, Some(i));
        }
        let has = |line: &str, w: &String| line.contains(w.as_str());
        if self.words.iter().all(|w| fields.contains(w.as_str())) {
            // The line that explains the match: the first with every word,
            // else the first with a word the shown name lacks.
            let line = fields
                .lines()
                .position(|l| self.words.iter().all(|w| has(l, w)))
                .or_else(|| {
                    fields
                        .lines()
                        .position(|l| self.words.iter().any(|w| has(l, w) && !has(shown, w)))
                });
            let in_names = self
                .words
                .iter()
                .all(|w| name(&|n| starts_word(n, w)).is_some());
            let tier = if in_names {
                PersonTier::WordPrefix
            } else {
                PersonTier::Other
            };
            return hit(tier, line);
        }
        if let Some(phone) = &self.phone {
            let line = fields.lines().skip(NAMES).position(|l| {
                let digits: String = l.chars().filter(char::is_ascii_digit).collect();
                digits.contains(phone)
            });
            if let Some(i) = line {
                return hit(PersonTier::Other, Some(NAMES + i));
            }
        }
        // An id is matched whole: a piece of one says nothing.
        (id == self.text).then(|| PersonHit {
            tier: PersonTier::Other,
            field: text.lines().next_back(),
        })
    }
}

/// Whether a word of `line` starts with `w`.
fn starts_word(line: &str, w: &str) -> bool {
    line.match_indices(w).any(|(i, _)| {
        !line[..i]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric)
    })
}

/// `s` without accents and in lowercase, and the letters that have no accent to
/// drop as their usual plain spelling ("Łukasz" is "lukasz"), written over
/// `out`. Line breaks are kept. What a people search compares, so what bolds its
/// matches compares it too.
pub fn fold_into(out: &mut String, s: &str) {
    out.clear();
    if s.is_ascii() {
        out.push_str(s);
        out.make_ascii_lowercase();
    } else {
        for c in fold_diacritics(s).chars().flat_map(char::to_lowercase) {
            match plain_letter(c) {
                Some(plain) => out.push_str(plain),
                None => out.push(c),
            }
        }
    }
}

/// How a lowercase letter without a decomposition is typed on a plain keyboard.
fn plain_letter(c: char) -> Option<&'static str> {
    Some(match c {
        'ł' => "l",
        'ø' => "o",
        'đ' | 'ð' => "d",
        'ı' => "i",
        'ħ' => "h",
        'æ' => "ae",
        'œ' => "oe",
        'ß' => "ss",
        'þ' => "th",
        _ => return None,
    })
}
