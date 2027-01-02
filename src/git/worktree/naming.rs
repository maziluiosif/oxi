//! Branch names for new work trees: from what the user or a task calls the work, else two
//! readable words.

use std::collections::HashSet;

use git2::{BranchType, Repository};

/// Longest branch name made from a title, without the prefix and a clash's number.
const MAX_SLUG: usize = 40;

const ADJECTIVES: &[&str] = &[
    "amber", "bold", "brave", "bright", "brisk", "calm", "clear", "clever", "cosy", "crisp",
    "eager", "early", "fair", "fleet", "fresh", "gentle", "glad", "golden", "happy", "honest",
    "jolly", "keen", "kind", "light", "lively", "lucky", "mellow", "merry", "mild", "neat",
    "nimble", "noble", "patient", "plucky", "proud", "quick", "quiet", "ready", "rosy", "silver",
    "sleek", "smart", "snug", "steady", "sunny", "swift", "tidy", "warm", "wise", "witty",
];

const NOUNS: &[&str] = &[
    "badger", "beaver", "birch", "bison", "brook", "canyon", "cedar", "comet", "coral", "crane",
    "dolphin", "falcon", "fern", "finch", "fjord", "fox", "gecko", "harbor", "hazel", "heron",
    "island", "ivy", "juniper", "koala", "lagoon", "lark", "lemur", "lynx", "maple", "marten",
    "meadow", "moose", "orchid", "otter", "owl", "panda", "pebble", "pine", "puffin", "raven",
    "reef", "robin", "salmon", "sparrow", "tiger", "tulip", "walrus", "willow", "wren", "zebra",
];

/// Two words such as `calm-otter`.
fn random_words() -> String {
    let pick = |words: &[&'static str]| words[rand::random::<u32>() as usize % words.len()];
    format!("{}-{}", pick(ADJECTIVES), pick(NOUNS))
}

/// `name` as (part of) a branch name: lowercase ASCII letters and digits joined by dashes.
/// `None` when it has none of those.
pub(super) fn slug(name: &str) -> Option<String> {
    let mut out = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if let Some(plain) = without_accent(c) {
            out.push_str(plain);
        } else if !matches!(c, '\'' | '’') && !is_combining(c) && !out.ends_with('-') {
            out.push('-');
        }
    }
    let mut slug = out.trim_matches('-');
    if slug.len() > MAX_SLUG {
        // Between words, unless that leaves too little. ASCII only: any index is a boundary.
        let cut = slug[..=MAX_SLUG]
            .rfind('-')
            .filter(|&at| at >= MAX_SLUG / 2)
            .unwrap_or(MAX_SLUG);
        slug = slug[..cut].trim_end_matches('-');
    }
    (!slug.is_empty()).then(|| slug.to_string())
}

fn is_combining(c: char) -> bool {
    ('\u{300}'..='\u{36f}').contains(&c)
}

/// The plain letters of an accented lowercase Latin one.
fn without_accent(c: char) -> Option<&'static str> {
    Some(match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => "a",
        'ç' | 'ć' | 'č' => "c",
        'ď' | 'đ' | 'ð' => "d",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => "e",
        'ğ' | 'ģ' => "g",
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'į' | 'ı' => "i",
        'ķ' => "k",
        'ĺ' | 'ļ' | 'ľ' | 'ł' => "l",
        'ñ' | 'ń' | 'ņ' | 'ň' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ő' => "o",
        'ŕ' | 'ř' => "r",
        'ś' | 'ş' | 'š' | 'ș' => "s",
        'ţ' | 'ť' | 'ț' => "t",
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' | 'ų' => "u",
        'ý' | 'ÿ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        'æ' => "ae",
        'œ' => "oe",
        'ß' => "ss",
        _ => return None,
    })
}

/// A free `oxi/…` branch name in `repo` for work called `name`; two random words when it has no
/// name, or none a branch can carry. A name in use gets `-2`, `-3`, …
pub(super) fn free_branch(repo: &Repository, name: Option<&str>) -> Option<String> {
    let taken = taken_names(repo);
    let is_free = |branch: &str| {
        // Refs are files: `oxi/fix` can't be made next to `oxi/fix/css`.
        let folder = format!("{branch}/");
        !taken.contains(branch) && !taken.iter().any(|t| t.starts_with(&folder))
    };
    let branch = |stem: &str| format!("{}{stem}", super::BRANCH_PREFIX);
    let stem = name.and_then(slug).unwrap_or_else(|| {
        // Other words read better than a number.
        (0..20)
            .map(|_| random_words())
            .find(|words| is_free(&branch(words)))
            .unwrap_or_else(random_words)
    });
    (1..1000)
        .map(|n| match n {
            1 => branch(&stem),
            n => format!("{}-{n}", branch(&stem)),
        })
        .find(|candidate| is_free(candidate))
}

/// Every local branch, and what remote ones are called locally: pushing to a name someone else
/// already uses would fail. Lowercase, since refs are files and some disks ignore case.
fn taken_names(repo: &Repository) -> HashSet<String> {
    repo.branches(None)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|(branch, kind)| {
            let name = branch.name().ok().flatten()?;
            let name = match kind {
                BranchType::Local => name,
                BranchType::Remote => name.split_once('/')?.1,
            };
            Some(name.to_lowercase())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_become_safe_branch_names() {
        let slugs = [
            ("Fix login", Some("fix-login")),
            (
                "  Fix: the   login/redirect!! ",
                Some("fix-the-login-redirect"),
            ),
            (
                "don't ~^:?*[\\ break..git.lock",
                Some("dont-break-git-lock"),
            ),
            ("Repară înregistrarea", Some("repara-inregistrarea")),
            ("Cafe\u{301} Straße", Some("cafe-strasse")),
            ("v2.0 @{now}", Some("v2-0-now")),
            ("-", None),
            ("修复登录", None),
            ("🎉", None),
            ("", None),
        ];
        for (name, expected) in slugs {
            assert_eq!(slug(name).as_deref(), expected, "{name:?}");
            if let Some(slug) = slug(name) {
                assert!(git2::Branch::name_is_valid(&format!("oxi/{slug}")).unwrap());
            }
        }
    }

    #[test]
    fn long_names_are_cut_between_words() {
        let name = slug("Rework the session store so that chats load twice as fast").unwrap();
        assert_eq!(name, "rework-the-session-store-so-that-chats");
        assert_eq!(slug(&"x".repeat(200)).unwrap().len(), MAX_SLUG);
    }

    #[test]
    fn words_are_valid_branch_names() {
        for word in ADJECTIVES.iter().chain(NOUNS) {
            assert_eq!(slug(word).as_deref(), Some(*word));
        }
    }
}
