use std::{error::Error, fmt, io};

/// A VICE-authored error reason with a stable code for translation.
/// `Display` shows the English text, so logs and core tests stay readable.
#[derive(Debug)]
pub struct Problem {
    pub code: &'static str,
    /// Named values the translated text interpolates, such as a version number.
    pub args: Vec<(&'static str, String)>,
    english: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.english)
    }
}

impl Error for Problem {}

impl Problem {
    /// Returns the problem carried by an error that VICE created, if any.
    pub fn of(error: &io::Error) -> Option<&Self> {
        error.get_ref()?.downcast_ref()
    }
}

pub(crate) fn problem(kind: io::ErrorKind, code: &'static str, english: &str) -> io::Error {
    problem_with(kind, code, english.to_owned(), Vec::new())
}

pub(crate) fn problem_with(
    kind: io::ErrorKind,
    code: &'static str,
    english: String,
    args: Vec<(&'static str, String)>,
) -> io::Error {
    io::Error::new(
        kind,
        Problem {
            code,
            args,
            english,
        },
    )
}
