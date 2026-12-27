//! Splits a typed line into a command, its arguments and an optional `>` or `>>` target.

#[derive(Debug, PartialEq, Eq)]
pub struct CommandLine {
    pub name: String,
    pub args: Vec<String>,
    /// Everything after the name as typed, without the redirection. For `echo`.
    pub text: String,
    pub redirect: Option<Redirect>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Redirect {
    pub append: bool,
    pub target: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    UnclosedQuote,
    Unsupported(char),
    BadRedirect,
}

/// Returns `None` for a blank line.
pub fn parse(line: &str) -> Result<Option<CommandLine>, ParseError> {
    let (command, redirect) = split_redirect(line)?;
    let command = command.trim();
    let mut args = words(command)?;
    if args.is_empty() {
        return match redirect {
            None => Ok(None),
            Some(_) => Err(ParseError::BadRedirect),
        };
    }
    let mut name = args.remove(0).to_lowercase();
    let typed_name = command.find(char::is_whitespace).unwrap_or(command.len());
    let mut text = command[typed_name..].trim().to_owned();

    // `cd..` and `cd\` work without a space, as people expect.
    if let Some(glued) = command.get(2..typed_name)
        && name.starts_with("cd")
        && glued.starts_with(['.', '\\', '/'])
    {
        args.insert(0, glued.to_owned());
        text = command[2..].to_owned();
        name.truncate(2);
    }
    Ok(Some(CommandLine {
        name,
        args,
        text,
        redirect,
    }))
}

fn split_redirect(line: &str) -> Result<(&str, Option<Redirect>), ParseError> {
    let mut quoted = false;
    for (i, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '|' | '&' | '<' if !quoted => return Err(ParseError::Unsupported(c)),
            '>' if !quoted => {
                let rest = &line[i + 1..];
                let append = rest.starts_with('>');
                let mut target = split_target(rest.strip_prefix('>').unwrap_or(rest))?;
                if target.len() != 1 {
                    return Err(ParseError::BadRedirect);
                }
                let target = target.remove(0);
                return Ok((&line[..i], Some(Redirect { append, target })));
            }
            _ => {}
        }
    }
    if quoted {
        return Err(ParseError::UnclosedQuote);
    }
    Ok((line, None))
}

fn split_target(text: &str) -> Result<Vec<String>, ParseError> {
    match split_redirect(text)? {
        (text, None) => words(text),
        _ => Err(ParseError::BadRedirect),
    }
}

fn words(text: &str) -> Result<Vec<String>, ParseError> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            c if c.is_whitespace() && !quoted => words.extend(word.take()),
            c => word.get_or_insert_default().push(c),
        }
    }
    if quoted {
        return Err(ParseError::UnclosedQuote);
    }
    words.extend(word);
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(line: &str) -> CommandLine {
        parse(line).unwrap().unwrap()
    }

    #[test]
    fn blank_lines_are_no_command() {
        assert_eq!(parse(""), Ok(None));
        assert_eq!(parse("  \t "), Ok(None));
    }

    #[test]
    fn splits_on_spaces_and_lowercases_only_the_name() {
        let c = ok("  COPY  Read.me   B ");
        assert_eq!(c.name, "copy");
        assert_eq!(c.args, ["Read.me", "B"]);
        assert_eq!(c.redirect, None);
    }

    #[test]
    fn quotes_group_words_and_keep_operators() {
        assert_eq!(ok(r#"cd "my docs""#).args, ["my docs"]);
        assert_eq!(ok(r#"cd my" "docs\"a b""#).args, [r"my docs\a b"]);
        assert_eq!(ok(r#"copy "" b"#).args, ["", "b"]);
        assert_eq!(ok(r#"type "a > b | c & d""#).args, ["a > b | c & d"]);
    }

    #[test]
    fn unclosed_quotes_are_an_error() {
        assert_eq!(parse(r#"cd "abc"#), Err(ParseError::UnclosedQuote));
        assert_eq!(parse(r#"echo x > "abc"#), Err(ParseError::UnclosedQuote));
    }

    #[test]
    fn redirection_with_and_without_spaces() {
        for (line, text, append, target) in [
            ("echo hi > a.txt", "hi", false, "a.txt"),
            ("echo hi>a.txt", "hi", false, "a.txt"),
            ("echo hi >> a.txt", "hi", true, "a.txt"),
            ("echo hi>>a.txt", "hi", true, "a.txt"),
            (r#"echo hi > "my file.txt" "#, "hi", false, "my file.txt"),
            ("echo > a.txt", "", false, "a.txt"),
        ] {
            let c = ok(line);
            assert_eq!(c.name, "echo", "{line}");
            assert_eq!(c.text, text, "{line}");
            let target = target.to_string();
            assert_eq!(c.redirect, Some(Redirect { append, target }), "{line}");
        }
    }

    #[test]
    fn echo_text_keeps_inner_spaces_and_quotes() {
        assert_eq!(ok(r#"echo  a   "b > c"  d "#).text, r#"a   "b > c"  d"#);
        assert_eq!(ok("echo ñ 日本").text, "ñ 日本");
    }

    #[test]
    fn bad_redirections_are_errors() {
        for line in [
            "echo hi >",
            "echo hi >>",
            "echo a > b c",
            "echo a > b > c",
            "echo a >>> b",
            "> a",
        ] {
            assert_eq!(parse(line), Err(ParseError::BadRedirect), "{line}");
        }
    }

    #[test]
    fn pipes_chains_and_input_redirection_are_refused_outside_quotes() {
        for (line, c) in [
            ("dir | more", '|'),
            ("a & b", '&'),
            ("a && b", '&'),
            ("type < x", '<'),
        ] {
            assert_eq!(parse(line), Err(ParseError::Unsupported(c)), "{line}");
        }
    }

    #[test]
    fn cd_can_be_glued_to_dots_and_slashes() {
        for (line, arg) in [
            ("cd..", ".."),
            (r"cd\", r"\"),
            (r"CD\a\b", r"\a\b"),
            ("cd/", "/"),
        ] {
            let c = ok(line);
            assert_eq!(
                (c.name.as_str(), c.args),
                ("cd", vec![arg.to_string()]),
                "{line}"
            );
        }
    }
}
