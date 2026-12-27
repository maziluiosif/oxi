//! Find in text: the one matching engine behind the find bars and Find in Files.

use std::borrow::Cow;
use std::ops::Range;

use regex::{Regex, RegexBuilder};

/// The regex, case and whole word options.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FindOptions {
    pub regex: bool,
    pub case_sensitive: bool,
    pub whole_word: bool,
}

/// The longest selection, in characters, that becomes the query when a search opens.
const MAX_SELECTED_QUERY: usize = 1000;

/// Whether the selection `text` becomes the query when a search opens: if it is short and on one
/// line.
pub(crate) fn is_query(text: &str) -> bool {
    !text.is_empty() && !text.contains('\n') && text.chars().count() <= MAX_SELECTED_QUERY
}

/// The query is not a valid regular expression.
#[derive(Debug)]
pub(crate) struct InvalidPattern;

impl std::fmt::Display for InvalidPattern {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Invalid pattern")
    }
}

/// A query, compiled once to search any number of texts with. An empty query matches nothing.
///
/// Literal queries are escaped and run through the same engine, so case folding is Unicode-aware
/// in every mode; `^`/`$` match at line boundaries (CRLF included), like Sublime.
pub(crate) struct FindPattern {
    /// `None` for an empty query.
    regex: Option<Regex>,
    options: FindOptions,
}

impl FindPattern {
    pub(crate) fn new(query: &str, options: FindOptions) -> Result<Self, InvalidPattern> {
        let source = if options.regex {
            Cow::Borrowed(query)
        } else {
            Cow::Owned(regex::escape(query))
        };
        let compile = || {
            RegexBuilder::new(&source)
                .case_insensitive(!options.case_sensitive)
                .multi_line(true)
                .crlf(true)
                .build()
        };
        let regex = (!query.is_empty()).then(compile).transpose();
        let regex = regex.map_err(|_| InvalidPattern)?;
        Ok(Self { regex, options })
    }

    /// Every non-empty, non-overlapping match in `text`, in order.
    pub(crate) fn matches<'a>(&'a self, text: &'a str) -> impl Iterator<Item = Range<usize>> + 'a {
        let found = self.regex.iter().flat_map(|regex| regex.find_iter(text));
        let ranges = found.map(|found| found.range());
        ranges.filter(|range| {
            !range.is_empty() && (!self.options.whole_word || is_whole_word(text, range))
        })
    }

    /// Whether anything in `text` matches.
    pub(crate) fn is_match(&self, text: &str) -> bool {
        self.matches(text).next().is_some()
    }
}

/// Whether no word goes on before or after `range` of `text`.
fn is_whole_word(text: &str, range: &Range<usize>) -> bool {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let before = text[..range.start].chars().next_back();
    let after = text[range.end..].chars().next();
    !before.is_some_and(is_word) && !after.is_some_and(is_word)
}

/// All matches of one query in one document revision.
#[derive(Default)]
pub(crate) struct FindResults {
    pub ranges: Vec<Range<usize>>,
    pub error: Option<InvalidPattern>,
    /// Kept for `$1`-style replacement expansion in regex mode.
    pattern: Option<FindPattern>,
}

/// Highlighting every hit of a one-letter query in a huge file is useless and slow.
const MAX_FIND_MATCHES: usize = 50_000;

/// Every match of `query` in one text, to show or replace. See [`FindPattern`].
pub(crate) fn find_matches(content: &str, query: &str, options: FindOptions) -> FindResults {
    match FindPattern::new(query, options) {
        Ok(pattern) => FindResults {
            ranges: pattern.matches(content).take(MAX_FIND_MATCHES).collect(),
            error: None,
            pattern: Some(pattern),
        },
        Err(error) => FindResults {
            error: Some(error),
            ..Default::default()
        },
    }
}

impl FindResults {
    /// Text that replaces the match at `range`: `$1`/`${name}` groups are expanded in regex
    /// mode, the replacement is inserted verbatim otherwise.
    pub(crate) fn replacement_for(
        &self,
        content: &str,
        range: &Range<usize>,
        replacement: &str,
    ) -> String {
        if let Some(pattern) = &self.pattern
            && pattern.options.regex
            && let Some(regex) = &pattern.regex
            && let Some(captures) = regex.captures_at(content, range.start)
            && captures.get(0).is_some_and(|found| found.range() == *range)
        {
            let mut expanded = String::new();
            captures.expand(replacement, &mut expanded);
            return expanded;
        }
        replacement.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_pattern_searches_any_number_of_texts() {
        let whole_word = FindOptions {
            whole_word: true,
            ..Default::default()
        };
        let pattern = FindPattern::new("ștergere", whole_word).unwrap();
        assert!(pattern.is_match("Rezolvă Ștergere"));
        assert!(!pattern.is_match("ștergerea"));
        assert_eq!(
            pattern.matches("Ștergere, ștergere").collect::<Vec<_>>(),
            [0..9, 11..20]
        );

        let regex = FindOptions {
            regex: true,
            ..Default::default()
        };
        let at_line_ends = FindPattern::new("^b$", regex).unwrap();
        assert!(at_line_ends.is_match("a\nb\nc"));
        assert!(!at_line_ends.is_match("ab\nbc"));
        // Matches no text, only places between.
        assert!(!FindPattern::new("x*", regex).unwrap().is_match("abc"));
        assert!(!FindPattern::new("", regex).unwrap().is_match("abc"));
        assert!(FindPattern::new("(", regex).is_err());
        assert!(FindPattern::new("(", whole_word).is_ok());
    }

    #[test]
    fn search_ranges_use_non_overlapping_matches() {
        let ranges = |content: &str, query: &str, case_sensitive: bool| {
            let options = FindOptions {
                case_sensitive,
                ..Default::default()
            };
            find_matches(content, query, options).ranges
        };
        assert_eq!(ranges("one two one", "one", true), vec![0..3, 8..11]);
        assert_eq!(ranges("One ONE", "one", false), vec![0..3, 4..7]);
        assert!(ranges("One ONE", "one", true).is_empty());
        assert!(ranges("anything", "", false).is_empty());
        // Literal mode treats regex syntax as plain text.
        assert_eq!(ranges("a.b axb", "a.b", true), vec![0..3]);
    }

    #[test]
    fn search_whole_word_and_regex_modes() {
        let whole_word = FindOptions {
            whole_word: true,
            ..Default::default()
        };
        assert_eq!(
            find_matches("foo foobar _foo foo", "foo", whole_word).ranges,
            vec![0..3, 16..19]
        );
        let regex = FindOptions {
            regex: true,
            case_sensitive: true,
            ..Default::default()
        };
        let results = find_matches("let a = 1;\r\nlet bc = 22;", r"^let (\w+)", regex);
        assert_eq!(results.ranges, vec![0..5, 12..18]);
        let content = "let a = 1;\r\nlet bc = 22;";
        assert_eq!(
            results.replacement_for(content, &results.ranges[1], "const $1"),
            "const bc"
        );
        // Empty matches (`x*`) are skipped rather than highlighted everywhere.
        assert_eq!(find_matches("axxb", "x*", regex).ranges, vec![1..3]);
        let invalid = find_matches("text", "(", regex);
        assert!(invalid.ranges.is_empty() && invalid.error.is_some());
    }
}
