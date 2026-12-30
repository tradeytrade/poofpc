//! Splits a typed line into commands joined by `&&` and `|`, with an optional `>` or `>>` target.

/// Longer lines are refused.
pub const LONGEST: usize = 32 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub struct CommandLine {
    pub name: String,
    pub args: Vec<String>,
    /// Everything after the name as typed, without the redirection. For `echo`.
    pub text: String,
}

/// Commands that hand their output to the next one. The last one may write it to a file.
#[derive(Debug, PartialEq, Eq)]
pub struct Pipeline {
    pub commands: Vec<CommandLine>,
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
    Unsupported(&'static str),
    BadRedirect,
    /// There is nothing before or after `|` or `&&`.
    MissingCommand,
    TooLong,
}

/// The pipelines of a line, to be run one after another while they succeed. None for a blank line.
pub fn parse(line: &str) -> Result<Vec<Pipeline>, ParseError> {
    if line.len() > LONGEST {
        return Err(ParseError::TooLong);
    }
    if line.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut pipelines = Vec::new();
    let mut commands = Vec::new();
    let mut rest = line;
    loop {
        let (text, operator, after) = split(rest)?;
        match operator {
            Operator::Pipe => commands.push(command(text)?.ok_or(ParseError::MissingCommand)?),
            Operator::Redirect { append } => {
                commands.push(command(text)?.ok_or(ParseError::BadRedirect)?);
                let (target, next, after) = split(after)?;
                let mut target = words(target)?;
                if target.len() != 1 || !matches!(next, Operator::And | Operator::End) {
                    return Err(ParseError::BadRedirect);
                }
                pipelines.push(Pipeline {
                    commands: std::mem::take(&mut commands),
                    redirect: Some(Redirect {
                        append,
                        target: target.remove(0),
                    }),
                });
                if next == Operator::End {
                    return Ok(pipelines);
                }
                rest = after;
                continue;
            }
            Operator::And | Operator::End => {
                commands.push(command(text)?.ok_or(ParseError::MissingCommand)?);
                pipelines.push(Pipeline {
                    commands: std::mem::take(&mut commands),
                    redirect: None,
                });
                if operator == Operator::End {
                    return Ok(pipelines);
                }
            }
        }
        rest = after;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operator {
    Pipe,
    And,
    Redirect { append: bool },
    End,
}

/// The text up to the first operator outside quotes, that operator, and what follows it.
fn split(line: &str) -> Result<(&str, Operator, &str), ParseError> {
    let mut quoted = false;
    for (i, c) in line.char_indices() {
        let rest = &line[i..];
        let (operator, length) = match c {
            '"' => {
                quoted = !quoted;
                continue;
            }
            _ if quoted => continue,
            '|' if rest.starts_with("||") => return Err(ParseError::Unsupported("||")),
            '|' => (Operator::Pipe, 1),
            '&' if rest.starts_with("&&") && !rest.starts_with("&&&") => (Operator::And, 2),
            '&' => return Err(ParseError::Unsupported("&")),
            '<' => return Err(ParseError::Unsupported("<")),
            '>' if rest.starts_with(">>") => (Operator::Redirect { append: true }, 2),
            '>' => (Operator::Redirect { append: false }, 1),
            _ => continue,
        };
        return Ok((&line[..i], operator, &rest[length..]));
    }
    if quoted {
        return Err(ParseError::UnclosedQuote);
    }
    Ok((line, Operator::End, ""))
}

fn command(text: &str) -> Result<Option<CommandLine>, ParseError> {
    let command = text.trim();
    let mut args = words(command)?;
    if args.is_empty() {
        return Ok(None);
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
    Ok(Some(CommandLine { name, args, text }))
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

    /// A line with a single command.
    fn ok(line: &str) -> CommandLine {
        let mut pipeline = parse(line).unwrap().pop().unwrap();
        assert_eq!((pipeline.commands.len(), pipeline.redirect), (1, None));
        pipeline.commands.remove(0)
    }

    /// The commands of a line, as in "name(arg,arg) | name() && name()".
    fn shape(line: &str) -> String {
        let pipelines = parse(line).unwrap();
        let command = |c: &CommandLine| format!("{}({})", c.name, c.args.join(","));
        let pipeline = |p: &Pipeline| {
            let commands: Vec<_> = p.commands.iter().map(command).collect();
            let to = p.redirect.as_ref().map(|r| format!(" > {}", r.target));
            commands.join(" | ") + &to.unwrap_or_default()
        };
        let pipelines: Vec<_> = pipelines.iter().map(pipeline).collect();
        pipelines.join(" && ")
    }

    #[test]
    fn blank_lines_are_no_command() {
        assert_eq!(parse(""), Ok(vec![]));
        assert_eq!(parse("  \t "), Ok(vec![]));
    }

    #[test]
    fn splits_on_spaces_and_lowercases_only_the_name() {
        let c = ok("  COPY  Read.me   B ");
        assert_eq!(c.name, "copy");
        assert_eq!(c.args, ["Read.me", "B"]);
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
            let mut pipelines = parse(line).unwrap();
            assert_eq!(pipelines.len(), 1, "{line}");
            let pipeline = pipelines.remove(0);
            assert_eq!(pipeline.commands[0].name, "echo", "{line}");
            assert_eq!(pipeline.commands[0].text, text, "{line}");
            let target = target.to_string();
            assert_eq!(
                pipeline.redirect,
                Some(Redirect { append, target }),
                "{line}"
            );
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
    fn pipes_and_chains_split_a_line() {
        for (line, want) in [
            ("dir | more", "dir() | more()"),
            ("dir|sort /r|head 3", "dir() | sort(/r) | head(3)"),
            ("mkdir a && cd a", "mkdir(a) && cd(a)"),
            ("cd..&&dir", "cd(..) && dir()"),
            ("a x | b > f.txt && c", "a(x) | b() > f.txt && c()"),
            (r#"find "a && b | c" x"#, "find(a && b | c,x)"),
        ] {
            assert_eq!(shape(line), want, "{line}");
        }
    }

    #[test]
    fn a_missing_command_is_an_error() {
        for line in [
            "| more",
            "dir |",
            "dir | | more",
            "&& a",
            "a &&",
            "a && && b",
            "a && | b",
        ] {
            assert_eq!(parse(line), Err(ParseError::MissingCommand), "{line}");
        }
    }

    #[test]
    fn a_redirection_must_end_its_pipeline() {
        assert_eq!(parse("a > x | b"), Err(ParseError::BadRedirect));
        assert_eq!(parse("a && > x"), Err(ParseError::BadRedirect));
        assert_eq!(shape("a > x && b >> y"), "a() > x && b() > y");
    }

    #[test]
    fn other_operators_are_refused_outside_quotes() {
        for (line, operator) in [
            ("a & b", "&"),
            ("a || b", "||"),
            ("type < x", "<"),
            ("a &&& b", "&"),
        ] {
            assert_eq!(
                parse(line),
                Err(ParseError::Unsupported(operator)),
                "{line}"
            );
        }
    }

    #[test]
    fn very_long_lines_are_refused() {
        assert_eq!(parse(&"x".repeat(LONGEST + 1)), Err(ParseError::TooLong));
        assert!(parse(&"x".repeat(LONGEST)).is_ok());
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
