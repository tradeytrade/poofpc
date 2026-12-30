//! What the text commands do with lines. Nothing here touches files.

use regex_lite::{Regex, RegexBuilder};
use std::cmp::Ordering;

/// Decides which lines `find` and `grep` show.
pub enum Matcher {
    Plain { text: String, ignore_case: bool },
    Pattern { regex: Regex, ignore_case: bool },
}

impl Matcher {
    pub fn plain(text: &str, ignore_case: bool) -> Self {
        let text = if ignore_case {
            text.to_lowercase()
        } else {
            text.to_owned()
        };
        Matcher::Plain { text, ignore_case }
    }

    pub fn pattern(pattern: &str, ignore_case: bool) -> Option<Self> {
        const LONGEST: usize = 1000;
        const LARGEST: usize = 1 << 20;
        // The engine only ignores the case of ASCII letters, so the others become lowercase here.
        let lower = |c: char| {
            let other = ignore_case && !c.is_ascii();
            let lower = other.then(|| c.to_lowercase());
            lower.into_iter().flatten().chain((!other).then_some(c))
        };
        let pattern: String = pattern.chars().flat_map(lower).collect();
        if pattern.len() > LONGEST {
            return None;
        }
        let regex = RegexBuilder::new(&pattern)
            .case_insensitive(ignore_case)
            .size_limit(LARGEST)
            .build();
        Some(Matcher::Pattern {
            regex: regex.ok()?,
            ignore_case,
        })
    }

    pub fn matches(&self, line: &str) -> bool {
        match self {
            Matcher::Plain { text, ignore_case } if *ignore_case => {
                line.to_lowercase().contains(text)
            }
            Matcher::Plain { text, .. } => line.contains(text),
            Matcher::Pattern { regex, ignore_case } if *ignore_case => {
                regex.is_match(&line.to_lowercase())
            }
            Matcher::Pattern { regex, .. } => regex.is_match(line),
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct Order {
    pub reverse: bool,
    pub unique: bool,
    pub numeric: bool,
}

pub fn sort(lines: &mut Vec<String>, order: Order) {
    if order.numeric {
        lines.sort_by(|a, b| number(a).partial_cmp(&number(b)).unwrap_or(Ordering::Equal));
    } else {
        lines.sort_by_cached_key(|l| l.to_lowercase());
    }
    if order.reverse {
        lines.reverse();
    }
    if order.unique {
        lines.dedup();
    }
}

/// The number at the start of a line. Lines without one come first.
fn number(line: &str) -> f64 {
    let line = line.trim_start();
    let end = line
        .char_indices()
        .find(|(i, c)| !(c.is_ascii_digit() || *c == '.' || *i == 0 && *c == '-'))
        .map_or(line.len(), |(i, _)| i);
    line[..end].parse().unwrap_or(f64::NEG_INFINITY)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Change<'a> {
    Same(&'a str),
    Removed(&'a str),
    Added(&'a str),
}

/// How to turn `old` into `new`. Very different long texts are reported as one large change.
pub fn diff<'a>(old: &[&'a str], new: &[&'a str]) -> Vec<Change<'a>> {
    const LARGEST_TABLE: usize = 16 << 20;
    let same = |(a, b): &(&&str, &&str)| a == b;
    let start = old.iter().zip(new).take_while(same).count();
    let (old_rest, new_rest) = (&old[start..], &new[start..]);
    let end = old_rest
        .iter()
        .rev()
        .zip(new_rest.iter().rev())
        .take_while(same)
        .count();
    let a = &old_rest[..old_rest.len() - end];
    let b = &new_rest[..new_rest.len() - end];

    let mut changes: Vec<_> = old[..start].iter().map(|l| Change::Same(l)).collect();
    let width = b.len() + 1;
    if (a.len() + 1).saturating_mul(width) > LARGEST_TABLE {
        changes.extend(a.iter().map(|l| Change::Removed(l)));
        changes.extend(b.iter().map(|l| Change::Added(l)));
    } else {
        // `common[i][j]` is the length of the longest common part of `a[i..]` and `b[j..]`.
        let mut common = vec![0_u32; (a.len() + 1) * width];
        for i in (0..a.len()).rev() {
            for j in (0..b.len()).rev() {
                common[i * width + j] = if a[i] == b[j] {
                    common[(i + 1) * width + j + 1] + 1
                } else {
                    common[(i + 1) * width + j].max(common[i * width + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < a.len() || j < b.len() {
            if i < a.len() && j < b.len() && a[i] == b[j] {
                changes.push(Change::Same(a[i]));
                (i, j) = (i + 1, j + 1);
            } else if j == b.len()
                || i < a.len() && common[(i + 1) * width + j] >= common[i * width + j + 1]
            {
                changes.push(Change::Removed(a[i]));
                i += 1;
            } else {
                changes.push(Change::Added(b[j]));
                j += 1;
            }
        }
    }
    changes.extend(old[old.len() - end..].iter().map(|l| Change::Same(l)));
    changes
}

/// Whether a name fits a pattern with `*` and `?`. Windows ignores case in names.
pub fn fits(pattern: &str, name: &str) -> bool {
    // By tradition this also means names without a dot.
    if pattern == "*.*" {
        return true;
    }
    let letters = |text: &str| text.to_lowercase().chars().collect::<Vec<_>>();
    let (pattern, name) = (letters(pattern), letters(name));
    let (mut p, mut n) = (0, 0);
    // Where to go on if the characters after the last `*` do not fit.
    let mut retry = None;
    while n < name.len() {
        if pattern.get(p) == Some(&'*') {
            retry = Some((p, n));
            p += 1;
        } else if pattern.get(p).is_some_and(|c| *c == '?' || *c == name[n]) {
            (p, n) = (p + 1, n + 1);
        } else if let Some((star, from)) = retry {
            retry = Some((star, from + 1));
            (p, n) = (star + 1, from + 1);
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

/// How many letters must change to turn one word into another.
pub fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let best = (diagonal + usize::from(x != *y))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            diagonal = std::mem::replace(&mut row[j + 1], best);
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards_match_whole_names_without_case() {
        for (pattern, name, want) in [
            ("*.txt", "a.TXT", true),
            ("*.txt", "a.txt.bak", false),
            ("a*c*e", "abcde", true),
            ("a*c*e", "abcd", false),
            ("?.md", "ñ.md", true),
            ("?.md", ".md", false),
            ("*", "", true),
            ("*.*", "Makefile", true),
            ("ÑAN*", "ñandú", true),
            ("a", "ab", false),
            ("*aab", "aaaab", true),
        ] {
            assert_eq!(fits(pattern, name), want, "{pattern} {name}");
        }
        // A naive matcher would never finish this one.
        assert!(!fits(
            &"*a".repeat(40),
            &"a".repeat(30).repeat(30).replace("aaaa", "aab")
        ));
    }

    #[test]
    fn matching_ignores_case_in_every_language_on_request() {
        for (pattern, line, ignore, want) in [
            ("ÑANDÚ", "un ñandú", true, true),
            ("ñandú", "UN ÑANDÚ", true, true),
            ("ñandú", "UN ÑANDÚ", false, false),
            (r"^a\S+z$", "A--Z", true, true),
            (r"^a\S+z$", "A - Z", true, false),
        ] {
            let matcher = Matcher::pattern(pattern, ignore).unwrap();
            assert_eq!(matcher.matches(line), want, "{pattern} {line}");
        }
        assert!(Matcher::plain("A.B", true).matches("xa.bx"));
        assert!(!Matcher::plain("a.b", false).matches("axb"));
        assert!(Matcher::pattern("(", false).is_none());
        assert!(Matcher::pattern(&"a".repeat(2000), false).is_none());
        assert!(Matcher::pattern("((a{1000}){1000}){1000}", false).is_none());
    }

    #[test]
    fn sorting() {
        let sorted = |lines: &str, order| {
            let mut lines: Vec<_> = lines.split(' ').map(str::to_owned).collect();
            sort(&mut lines, order);
            lines.join(" ")
        };
        let order = Order::default();
        assert_eq!(sorted("b A c a", order), "A a b c");
        assert_eq!(
            sorted(
                "b a c",
                Order {
                    reverse: true,
                    ..order
                }
            ),
            "c b a"
        );
        assert_eq!(
            sorted(
                "b a b a",
                Order {
                    unique: true,
                    ..order
                }
            ),
            "a b"
        );
        assert_eq!(
            sorted(
                "10 9 -1 x 2.5",
                Order {
                    numeric: true,
                    ..order
                }
            ),
            "x -1 2.5 9 10"
        );
    }

    #[test]
    fn differences_are_the_smallest_ones() {
        let show = |old: &str, new: &str| {
            let (old, new): (Vec<_>, Vec<_>) = (old.split(' ').collect(), new.split(' ').collect());
            let text = |c: &Change| match c {
                Change::Same(l) => format!("={l}"),
                Change::Removed(l) => format!("-{l}"),
                Change::Added(l) => format!("+{l}"),
            };
            diff(&old, &new)
                .iter()
                .map(text)
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(show("a b c", "a b c"), "=a =b =c");
        assert_eq!(show("a b c d", "a x c d"), "=a -b +x =c =d");
        assert_eq!(show("a b c d e", "b c x e"), "-a =b =c -d +x =e");
        assert_eq!(show("a a", "a a a"), "=a =a +a");
        let long: Vec<String> = (0..9000).map(|i| i.to_string()).collect();
        let long: Vec<&str> = long.iter().map(String::as_str).collect();
        let other = vec!["x"; 9000];
        assert_eq!(diff(&long, &other).len(), 18_000);
    }

    #[test]
    fn distances_count_typing_mistakes() {
        for (a, b, want) in [
            ("dir", "dir", 0),
            ("dri", "dir", 2),
            ("mkidr", "mkdir", 2),
            ("tre", "tree", 1),
            ("", "ab", 2),
        ] {
            assert_eq!(distance(a, b), want, "{a} {b}");
        }
    }
}
