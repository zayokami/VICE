//! A hidden wanted-level easter egg. Ten consecutive leak detections raise six
//! stars; the streak then resets. The counter lives beside the settings, never
//! leaves the machine, and is independent of the leak guard's own exit logic.

use std::fs;
use std::path::Path;

const THRESHOLD: u32 = 10;
const FILE: &str = "heat";

/// Records one detection. Returns true on the attempt that completes the
/// streak, then starts the next streak from zero.
pub fn record_attempt(root: &Path) -> bool {
    let path = root.join(FILE);
    let previous = fs::read_to_string(&path)
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
        .unwrap_or(0);
    let next = previous.saturating_add(1);
    let triggered = next >= THRESHOLD;
    let stored = if triggered { 0 } else { next };
    let written = fs::create_dir_all(root)
        .and_then(|()| fs::write(&path, stored.to_string()))
        .is_ok();
    // If the reset cannot be persisted, stay quiet rather than raising the
    // same six-star celebration on every later detection.
    triggered && written
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn ten_attempts_raise_the_stars_once_then_reset() {
        let temp = tempdir().unwrap();
        for _ in 0..9 {
            assert!(!record_attempt(temp.path()));
        }
        assert!(record_attempt(temp.path()));
        assert!(!record_attempt(temp.path()));
        assert_eq!(fs::read_to_string(temp.path().join(FILE)).unwrap(), "1");
    }

    #[test]
    fn a_damaged_counter_starts_from_zero() {
        let temp = tempdir().unwrap();
        fs::write(temp.path().join(FILE), "not a number").unwrap();
        assert!(!record_attempt(temp.path()));
        assert_eq!(fs::read_to_string(temp.path().join(FILE)).unwrap(), "1");
    }
}
