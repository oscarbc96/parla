//! The replay window of design doc section 4.5: the SRTP model of RFC 3711 section
//! 3.3.2, 256 counters per KID.

/// A sliding window over the highest counter seen and the 255 below it.
#[derive(Clone, Debug, Default)]
pub struct ReplayWindow {
    /// Highest accepted counter, if any.
    highest: Option<u64>,
    /// Bit `i` set: counter `highest - i` was accepted.
    seen: [u64; 4],
}

impl ReplayWindow {
    /// Window size in counters.
    pub const SIZE: u64 = 256;

    /// True when `ctr` is new and inside the window. Checked before decrypting; the
    /// window moves only through [`ReplayWindow::accept`], after the tag verified.
    pub fn check(&self, ctr: u64) -> bool {
        match self.highest {
            None => true,
            Some(h) if ctr > h => true,
            Some(h) => {
                let age = h - ctr;
                age < Self::SIZE && !self.bit(age)
            }
        }
    }

    /// Records an authenticated counter.
    pub fn accept(&mut self, ctr: u64) {
        match self.highest {
            Some(h) if ctr <= h => {
                let age = h - ctr;
                if age < Self::SIZE {
                    self.set(age);
                }
            }
            Some(h) => {
                self.shift(ctr - h);
                self.highest = Some(ctr);
                self.set(0);
            }
            None => {
                self.highest = Some(ctr);
                self.set(0);
            }
        }
    }

    fn bit(&self, age: u64) -> bool {
        self.seen[(age / 64) as usize] & (1 << (age % 64)) != 0
    }

    fn set(&mut self, age: u64) {
        self.seen[(age / 64) as usize] |= 1 << (age % 64);
    }

    /// Ages every entry by `by`: bit i moves to bit i + by.
    fn shift(&mut self, by: u64) {
        if by >= Self::SIZE {
            self.seen = [0; 4];
            return;
        }
        let words = (by / 64) as usize;
        let bits = (by % 64) as u32;
        let old = self.seen;
        for i in (0..4).rev() {
            let mut v = 0u64;
            if i >= words {
                v = old[i - words] << bits;
                if bits > 0 && i > words {
                    v |= old[i - words - 1] >> (64 - bits);
                }
            }
            self.seen[i] = v;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_a_set_model() {
        // A deterministic pseudo-random walk compared against a plain set.
        let mut w = ReplayWindow::default();
        let mut model = std::collections::BTreeSet::new();
        let mut highest: Option<u64> = None;
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        for _ in 0..20_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let base = highest.unwrap_or(0);
            let ctr = (base + (x % 400)).saturating_sub(300);
            let expected = match highest {
                None => true,
                Some(h) => ctr > h || (h - ctr < 256 && !model.contains(&ctr)),
            };
            assert_eq!(w.check(ctr), expected, "ctr {ctr} highest {highest:?}");
            if expected {
                w.accept(ctr);
                model.insert(ctr);
                highest = Some(highest.map_or(ctr, |h| h.max(ctr)));
            }
        }
    }

    #[test]
    fn large_jumps_clear_the_window() {
        let mut w = ReplayWindow::default();
        w.accept(0);
        w.accept(10_000);
        assert!(!w.check(10_000));
        assert!(w.check(9_999));
        assert!(!w.check(0));
    }
}
