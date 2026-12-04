//! Comparing a calculated SHA-256 digest with a reference value the user pastes.

/// What the pasted reference says about the calculated digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comparison {
    /// The reference is empty: nothing to compare.
    None,
    /// The reference is not 64 hexadecimal digits once spaces and dashes are removed.
    Invalid,
    Match,
    Mismatch,
}

/// Normalises a pasted reference: drops whitespace, dashes, and colons, ignores case,
/// and accepts an optional `sha256:` prefix. Returns `None` unless 64 hex digits remain.
pub fn normalize(reference: &str) -> Option<String> {
    let trimmed = reference.trim_start_matches('\u{feff}').trim();
    let body = trimmed
        .get(..7)
        .filter(|prefix| prefix.eq_ignore_ascii_case("sha256:"))
        .map_or(trimmed, |_| &trimmed[7..]);
    let digits: String = body
        .chars()
        .filter(|ch| !ch.is_whitespace() && !matches!(ch, '-' | ':'))
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    (digits.len() == 64 && digits.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(digits)
}

pub fn compare(digest: &str, reference: &str) -> Comparison {
    if reference.trim().is_empty() {
        return Comparison::None;
    }
    match normalize(reference) {
        None => Comparison::Invalid,
        Some(reference) if reference == digest => Comparison::Match,
        Some(_) => Comparison::Mismatch,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIGEST: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    #[test]
    fn a_utf8_bom_before_the_reference_is_ignored() {
        assert_eq!(
            normalize(&format!("\u{feff}{DIGEST}")).as_deref(),
            Some(DIGEST)
        );
    }

    #[test]
    fn references_match_regardless_of_case_spacing_and_prefix() {
        for reference in [
            DIGEST,
            "E3B0C44298FC1C149AFBF4C8996FB92427AE41E4649B934CA495991B7852B855",
            "e3b0c442 98fc1c14 9afbf4c8 996fb924 27ae41e4 649b934c a495991b 7852b855",
            "  sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\n",
            "SHA256: e3b0-c442-98fc-1c14-9afb-f4c8-996f-b924-27ae-41e4-649b-934c-a495-991b-7852-b855",
        ] {
            assert_eq!(
                compare(DIGEST, reference),
                Comparison::Match,
                "{reference:?}"
            );
        }
    }

    #[test]
    fn a_different_or_malformed_reference_is_reported_as_such() {
        let other = format!("{}0", &DIGEST[..63]);
        assert_eq!(compare(DIGEST, &other), Comparison::Mismatch);
        assert_eq!(compare(DIGEST, ""), Comparison::None);
        assert_eq!(compare(DIGEST, "   "), Comparison::None);
        assert_eq!(compare(DIGEST, &DIGEST[..63]), Comparison::Invalid);
        assert_eq!(compare(DIGEST, &format!("{DIGEST}0")), Comparison::Invalid);
        assert_eq!(
            compare(DIGEST, &format!("{}g", &DIGEST[..63])),
            Comparison::Invalid
        );
        assert_eq!(
            compare(DIGEST, "md5:d41d8cd98f00b204e9800998ecf8427e"),
            Comparison::Invalid
        );
    }
}
