//! Names of the organisations people from outside belong to.
//!
//! A user object carries only a team id; its name comes from `team.info` with
//! `team=<id>`. Everything here is bounded and per session: at most
//! [`NAMES_MAX`] names (the oldest is evicted), [`ASKED_MAX`] teams ever asked
//! (a failed ask is not retried, and past the cap nothing more is asked) and
//! [`WAITING_MAX`] members held until their name arrives (later ones are
//! dropped: they get the name when they are mapped again).

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use domain::Member;

pub(crate) const NAMES_MAX: usize = 64;
pub(crate) const ASKED_MAX: usize = 256;
pub(crate) const WAITING_MAX: usize = 256;

#[derive(Default)]
pub(crate) struct Orgs {
    /// Team id to name, oldest first.
    names: VecDeque<(String, Arc<str>)>,
    /// Teams asked (in flight, answered or failed) this session.
    asked: HashSet<String>,
    /// Asked teams whose answer failed (a subset of `asked`).
    failed: HashSet<String>,
    /// External members seen before their team's name was known.
    waiting: Vec<(String, Member)>,
}

impl Orgs {
    pub(crate) fn name_of(&self, team: &str) -> Option<Arc<str>> {
        self.names
            .iter()
            .find(|(t, _)| t == team)
            .map(|(_, n)| n.clone())
    }

    /// Sets the organisation on an external member. When the name is not
    /// known, remembers the member and says whether `team` should be asked now
    /// (once per team and session).
    pub(crate) fn note(&mut self, team: &str, m: &mut Member) -> bool {
        if let Some(name) = self.name_of(team) {
            m.org = Some(name);
            return false;
        }
        if self.failed.contains(team) {
            return false;
        }
        // Past the cap a new team is never asked, so its members do not wait.
        let ask = !self.asked.contains(team);
        if ask && self.asked.len() >= ASKED_MAX {
            return false;
        }
        if let Some(w) = self.waiting.iter_mut().find(|(_, w)| w.id == m.id) {
            w.1 = m.clone();
        } else if self.waiting.len() < WAITING_MAX {
            self.waiting.push((team.to_string(), m.clone()));
        }
        if ask {
            self.asked.insert(team.to_string());
        }
        ask
    }

    /// Records a name and returns the waiting members of that team with it set.
    pub(crate) fn named(&mut self, team: &str, name: &str) -> Vec<Member> {
        let name: Arc<str> = Arc::from(name);
        self.names.retain(|(t, _)| t != team);
        if self.names.len() >= NAMES_MAX
            && let Some((gone, _)) = self.names.pop_front()
        {
            // An evicted name may be asked again when its people come back.
            self.asked.remove(&gone);
        }
        self.names.push_back((team.to_string(), name.clone()));
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|(t, _)| t == team);
        self.waiting = rest;
        mine.into_iter()
            .map(|(_, mut m)| {
                m.org = Some(name.clone());
                m
            })
            .collect()
    }

    /// The ask failed: the waiting members of the team are let go (the team
    /// stays in `asked`, so it is not asked again this session).
    pub(crate) fn failed(&mut self, team: &str) {
        self.failed.insert(team.to_string());
        self.waiting.retain(|(t, _)| t != team);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::test_support::member;

    fn external(id: &str) -> Member {
        let mut m = member(id, id);
        m.external = true;
        m
    }

    #[test]
    fn asks_once_per_team_and_hands_back_the_waiting_members() {
        let mut o = Orgs::default();
        let (mut a, mut b) = (external("U1"), external("U2"));
        assert!(o.note("T2", &mut a));
        assert!(!o.note("T2", &mut b));
        let out = o.named("T2", "Acme");
        assert_eq!(out.len(), 2);
        assert!(out.iter().all(|m| m.org.as_deref() == Some("Acme")));
        let mut c = external("U3");
        assert!(!o.note("T2", &mut c));
        assert_eq!(c.org.as_deref(), Some("Acme"));
    }

    #[test]
    fn a_failed_team_is_not_asked_again() {
        let mut o = Orgs::default();
        let mut a = external("U1");
        assert!(o.note("T2", &mut a));
        o.failed("T2");
        assert!(!o.note("T2", &mut a));
        assert!(o.waiting.is_empty());
    }

    #[test]
    fn names_are_capped_and_the_oldest_goes() {
        let mut o = Orgs::default();
        for i in 0..NAMES_MAX + 5 {
            o.named(&format!("T{i}"), "n");
        }
        assert_eq!(o.names.len(), NAMES_MAX);
        assert!(o.name_of("T0").is_none());
        assert!(o.name_of(&format!("T{}", NAMES_MAX + 4)).is_some());
    }

    #[test]
    fn waiting_members_and_asked_teams_are_capped() {
        let mut o = Orgs::default();
        for i in 0..ASKED_MAX + 10 {
            let mut m = external(&format!("U{i}"));
            o.note(&format!("T{i}"), &mut m);
        }
        assert_eq!(o.asked.len(), ASKED_MAX);
        assert_eq!(o.waiting.len(), WAITING_MAX);
        // A team past the cap is not asked, so its member does not wait.
        o.waiting.clear();
        let mut late = external("ULATE");
        assert!(!o.note("TLATE", &mut late));
        assert!(o.waiting.is_empty());
    }

    #[test]
    fn an_evicted_name_is_asked_again() {
        let mut o = Orgs::default();
        let mut a = external("U1");
        assert!(o.note("T0", &mut a));
        o.named("T0", "First");
        for i in 1..=NAMES_MAX {
            o.named(&format!("T{i}"), "n");
        }
        assert!(o.name_of("T0").is_none());
        let mut b = external("U2");
        assert!(o.note("T0", &mut b));
    }
}
