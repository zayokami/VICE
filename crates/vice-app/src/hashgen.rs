//! The Joaat hash generator: the 32-bit name hash RAGE uses for vehicles,
//! weapons, maps, and archive entries.

use gpui_kit::{Entity, Subscription, component::input::InputState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Algorithm {
    /// Names are hashed without ASCII case, as the game looks them up.
    Default,
    /// The exact bytes, including their case.
    CaseSensitive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Hex,
    Unsigned,
    Signed,
}

impl Algorithm {
    pub fn hash(self, text: &str) -> u32 {
        match self {
            Self::Default => crate::rpf::joaat(text),
            Self::CaseSensitive => crate::rpf::joaat_case_sensitive(text),
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Default => "hashgen.default",
            Self::CaseSensitive => "hashgen.case_sensitive",
        }
    }
}

impl Format {
    pub fn format(self, hash: u32) -> String {
        match self {
            Self::Hex => format!("0x{hash:08X}"),
            Self::Unsigned => hash.to_string(),
            Self::Signed => (hash as i32).to_string(),
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Hex => "hashgen.hex",
            Self::Unsigned => "hashgen.unsigned",
            Self::Signed => "hashgen.signed",
        }
    }
}

/// The open hash generator surface. The input keeps its text while the surface
/// is closed and reopened.
pub struct HashGenerator {
    pub input: Entity<InputState>,
    pub _events: Subscription,
    pub algorithm: Algorithm,
    pub format: Format,
    pub result: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_a_hash_in_each_output_form() {
        assert_eq!(Format::Hex.format(0xB779_A091), "0xB779A091");
        assert_eq!(Format::Unsigned.format(0xB779_A091), "3078201489");
        assert_eq!(Format::Signed.format(0xB779_A091), "-1216765807");
        assert_eq!(Format::Signed.format(1), "1");
    }

    #[test]
    fn each_choice_has_its_own_label_key() {
        assert_eq!(Algorithm::Default.label_key(), "hashgen.default");
        assert_eq!(
            Algorithm::CaseSensitive.label_key(),
            "hashgen.case_sensitive"
        );
        assert_eq!(Format::Hex.label_key(), "hashgen.hex");
        assert_eq!(Format::Unsigned.label_key(), "hashgen.unsigned");
        assert_eq!(Format::Signed.label_key(), "hashgen.signed");
    }

    #[test]
    fn default_ignores_case_and_sensitive_keeps_it() {
        assert_eq!(Algorithm::Default.hash("Adder"), 0xB779_A091);
        assert_eq!(Algorithm::Default.hash("adder"), 0xB779_A091);
        assert_ne!(
            Algorithm::CaseSensitive.hash("Adder"),
            Algorithm::Default.hash("adder")
        );
    }
}
