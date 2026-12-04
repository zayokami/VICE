//! The hidden Magic 8-Ball easter egg: hold Shift and type HOWSMYLUCK on Home.
//!
//! The replies are the twenty classic Magic 8-Ball answers. A clock-seeded
//! xorshift generator picks one, so the roll stays local and needs no
//! random-number dependency.

use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

/// The word to type while Shift is held.
pub const SECRET: &str = "howsmyluck";

/// Translation keys for the twenty classic replies, in their original order.
pub const ANSWER_KEYS: [&str; 20] = [
    "eightball.answer.certain",
    "eightball.answer.decidedly_so",
    "eightball.answer.without_a_doubt",
    "eightball.answer.yes_definitely",
    "eightball.answer.rely_on_it",
    "eightball.answer.as_i_see_it",
    "eightball.answer.most_likely",
    "eightball.answer.outlook_good",
    "eightball.answer.yes",
    "eightball.answer.signs_point_to_yes",
    "eightball.answer.reply_hazy",
    "eightball.answer.ask_again_later",
    "eightball.answer.better_not_tell",
    "eightball.answer.cannot_predict",
    "eightball.answer.concentrate",
    "eightball.answer.dont_count_on_it",
    "eightball.answer.my_reply_is_no",
    "eightball.answer.sources_say_no",
    "eightball.answer.outlook_not_good",
    "eightball.answer.very_doubtful",
];

/// Distinguishes rolls that land in the same clock tick.
static SEED_TICKS: AtomicU64 = AtomicU64::new(0);

/// Tracks Shift + HOWSMYLUCK. Another key, another modifier, a Shift release,
/// or leaving Home starts the word over.
#[derive(Default)]
pub struct Sequence {
    matched: usize,
}

impl Sequence {
    pub fn reset(&mut self) {
        self.matched = 0;
    }

    /// Feeds one key-down. Returns true exactly when the secret completes.
    pub fn press(&mut self, key: &str, shift: bool, other_modifiers: bool) -> bool {
        if !shift || other_modifiers {
            self.reset();
            return false;
        }
        let letter = match key.as_bytes() {
            [letter] if letter.is_ascii_alphabetic() => letter.to_ascii_lowercase(),
            _ => {
                self.reset();
                return false;
            }
        };
        if letter == SECRET.as_bytes()[self.matched] {
            self.matched += 1;
        } else if letter == SECRET.as_bytes()[0] {
            self.matched = 1;
        } else {
            self.reset();
            return false;
        }
        if self.matched == SECRET.len() {
            self.reset();
            true
        } else {
            false
        }
    }
}

/// A small xorshift64 generator; its state is clock-seeded and never zero.
pub struct Fortune {
    state: u64,
}

impl Fortune {
    pub fn new() -> Self {
        let ticks = SEED_TICKS.fetch_add(1, Ordering::Relaxed);
        Self::from_seed(nanos() ^ ticks.wrapping_mul(0x9E37_79B9_7F4A_7C15))
    }

    fn from_seed(seed: u64) -> Self {
        let state = mix(seed);
        Self {
            state: if state == 0 {
                0x9E37_79B9_7F4A_7C15
            } else {
                state
            },
        }
    }

    /// Advances the generator and returns one of the twenty reply indexes.
    pub fn roll(&mut self) -> usize {
        let mut next = self.state;
        next ^= next << 13;
        next ^= next >> 7;
        next ^= next << 17;
        self.state = next;
        (next % ANSWER_KEYS.len() as u64) as usize
    }
}

impl Default for Fortune {
    fn default() -> Self {
        Self::new()
    }
}

fn nanos() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(0x5EED_CAFE)
}

fn mix(mut value: u64) -> u64 {
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^ (value >> 31)
}

#[cfg(test)]
mod tests {
    use super::{ANSWER_KEYS, Fortune, SECRET, Sequence};

    fn type_secret(sequence: &mut Sequence) -> bool {
        let mut completed = false;
        for letter in SECRET.chars() {
            completed = sequence.press(&letter.to_string(), true, false);
        }
        completed
    }

    #[test]
    fn the_secret_completes_only_with_shift_held() {
        let mut sequence = Sequence::default();
        for letter in SECRET.chars() {
            assert!(!sequence.press(&letter.to_string(), false, false));
        }
        assert!(!sequence.press("k", false, false));
        assert!(type_secret(&mut sequence));
    }

    #[test]
    fn other_modifiers_and_shift_release_start_over() {
        let mut sequence = Sequence::default();
        assert!(!sequence.press("h", true, false));
        assert!(!sequence.press("o", true, true));
        assert!(type_secret(&mut sequence));

        let mut sequence = Sequence::default();
        assert!(!sequence.press("h", true, false));
        sequence.reset();
        assert!(!sequence.press("o", true, false));
        assert!(type_secret(&mut sequence));
    }

    #[test]
    fn a_wrong_key_restarts_when_it_matches_the_first_letter() {
        let mut sequence = Sequence::default();
        assert!(!sequence.press("h", true, false));
        assert!(!sequence.press("o", true, false));
        assert!(!sequence.press("x", true, false));
        assert!(!sequence.press("h", true, false));
        assert!(!sequence.press("o", true, false));
        assert!(!sequence.press("w", true, false));
        assert!(!sequence.press("s", true, false));
        assert!(!sequence.press("m", true, false));
        assert!(!sequence.press("y", true, false));
        assert!(!sequence.press("l", true, false));
        assert!(!sequence.press("u", true, false));
        assert!(!sequence.press("c", true, false));
        assert!(sequence.press("k", true, false));
    }

    #[test]
    fn modifiers_and_non_letters_never_finish_the_word() {
        let mut sequence = Sequence::default();
        assert!(!sequence.press("shift", true, false));
        assert!(!sequence.press("enter", true, false));
        assert!(!sequence.press("h", true, false));
        assert!(!sequence.press("h", true, false));
        assert!(type_secret(&mut sequence));
    }

    #[test]
    fn the_fortune_covers_the_twenty_classic_replies() {
        let mut fortune = Fortune::new();
        let mut seen = [false; ANSWER_KEYS.len()];
        for _ in 0..500 {
            seen[fortune.roll()] = true;
        }
        assert!(seen.into_iter().all(|seen| seen));
    }

    #[test]
    fn a_zero_seed_is_replaced_and_still_rolls() {
        let mut fortune = Fortune::from_seed(0);
        assert!(fortune.roll() < ANSWER_KEYS.len());
        assert_ne!(fortune.state, 0);
    }
}
