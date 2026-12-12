use alloc::{string::String, vec, vec::Vec};

use crate::protocol::{Command, MAX_ARGUMENT, MAX_STAGES};
pub fn parse(line: &str) -> Result<Command, &'static str> {
    let mut cmd = Command {
        stages: vec![Vec::new()],
        ..Command::default()
    };
    let mut word = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut started = false;
    let mut redirect = None;
    let mut chars = line.chars().chain([' ']).peekable();
    while let Some(ch) = chars.next() {
        if cmd.background && !ch.is_whitespace() {
            return Err("& must come last");
        }
        if escaped {
            word.push(ch);
            escaped = false;
        } else if ch == '\\' && quote != Some('\'') {
            escaped = true;
            started = true;
        } else if let Some(q) = quote {
            if q == ch {
                quote = None;
            } else {
                word.push(ch);
            }
        } else if matches!(ch, '\'' | '"') {
            quote = Some(ch);
            started = true;
        } else if ch.is_whitespace() || matches!(ch, '|' | '<' | '>' | '&') {
            let stage = cmd.stages.last_mut().unwrap();
            if started {
                let arg = core::mem::take(&mut word);
                if arg.len() > MAX_ARGUMENT {
                    return Err("Argument exceeds 255 bytes");
                }
                match redirect.take() {
                    Some('<') => cmd.input = Some(arg),
                    Some('>') => cmd.output = Some(arg),
                    _ => {
                        if stage.len() == 8 {
                            return Err("Too many arguments");
                        }
                        stage.push(arg);
                    }
                }
                started = false;
            }
            if ch.is_whitespace() {
                continue;
            }
            if redirect.is_some() {
                return Err("Missing redirection path");
            }
            match ch {
                '|' if stage.is_empty() => return Err("Missing pipeline stage"),
                '|' if cmd.output.is_some() => return Err("Redirect only the last stage"),
                '|' if cmd.stages.len() == MAX_STAGES => return Err("At most 16 stages"),
                '|' => cmd.stages.push(Vec::new()),
                '<' if cmd.input.is_some() || cmd.stages.len() != 1 => {
                    return Err("Redirect only the first input")
                }
                '>' if cmd.output.is_some() => return Err("Duplicate output"),
                '>' if chars.peek() == Some(&'>') => {
                    chars.next();
                    cmd.append = true;
                    redirect = Some('>')
                }
                '&' => cmd.background = true,
                _ => redirect = Some(ch),
            }
        } else {
            word.push(ch);
            started = true;
        }
    }
    if started || quote.is_some() {
        return Err("Unfinished quote or escape");
    }
    if redirect.is_some() {
        return Err("Missing redirection path");
    }
    if cmd.stages.iter().any(|v| v.is_empty() || v[0].is_empty()) {
        return Err("Missing command");
    }
    if cmd.input.as_deref() == Some("") || cmd.output.as_deref() == Some("") {
        return Err("Empty path");
    }
    Ok(cmd)
}

#[cfg(test)]
use crate::protocol::resolve;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quoted_operators_and_empty_arguments() {
        let c = parse(r#"echo 'a|b' "x y" "" z\&|uppercase|words >/tmp/n &"#).unwrap();
        assert_eq!(c.stages[0], ["echo", "a|b", "x y", "", "z&"]);
        assert_eq!(c.stages.len(), 3);
        assert_eq!(c.output.as_deref(), Some("/tmp/n"));
        assert!(c.background);
        assert_eq!(
            parse("cat<server.log|lines").unwrap().input.as_deref(),
            Some("server.log")
        );
    }
    #[test]
    fn reject_partial_commands_before_launch() {
        for bad in [
            "| cat",
            "cat |",
            "cat >",
            "a>>>b",
            "echo 'x",
            "abc\\",
            "a & b",
            "a > b | c",
            "a|b|c|d|e|f|g|h|i|j|k|l|m|n|o|p|q",
            "a|b<c",
            "a >x >y",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn append_round_trip() {
        let cmd = parse("echo x >> /home/log").unwrap();
        assert!(Command::decode(&cmd.encode()).unwrap().append);
        assert!(parse("echo x > > foo").is_err());
    }
    #[test]
    fn pipeline_limit_matches_the_request_decoder() {
        let mut cmd = parse(&["cat"; 16].join("|")).unwrap();
        assert_eq!(Command::decode(&cmd.encode()).unwrap().stages.len(), 16);
        cmd.stages.push(vec![String::from("cat")]);
        assert!(Command::decode(&cmd.encode()).is_none());
    }
    #[test]
    fn argument_uses_the_whole_length_byte() {
        let name = "x".repeat(255);
        let cmd = parse(&alloc::format!("edit {name}")).unwrap();
        assert_eq!(Command::decode(&cmd.encode()).unwrap().stages[0][1], name);
        assert!(parse(&alloc::format!("edit {name}z")).is_err());
    }
    #[test]
    fn absolute_and_relative_paths() {
        assert_eq!(resolve("/data", "./file"), "/data/file");
        assert_eq!(resolve("/data", "../tmp/n"), "/tmp/n");
        assert_eq!(resolve("/tmp", "/../../data//log"), "/data/log");
    }
}
