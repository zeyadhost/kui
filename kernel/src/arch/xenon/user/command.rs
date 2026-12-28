//! The shell interprets operators only for native programs. Quoted arguments
//! are literal, including pipe characters and a trailing ampersand.
use alloc::vec::Vec;

pub const MAX_PROCESSES: usize = 6;

pub struct Pipeline<'a> {
    pub stages: Vec<(&'a str, &'a str)>,
    pub background: bool,
}

pub fn program(s: &str) -> bool {
    matches!(s, "say" | "count" | "upper" | "copy" | "show" | "save")
}

pub fn parse(s: &str) -> Result<Pipeline<'_>, &'static str> {
    let mut quoted = false;
    let mut stages = Vec::new();
    let mut start = 0;
    let mut background = false;
    for (i, c) in s.char_indices().chain(core::iter::once((s.len(), '\0'))) {
        match c {
            '"' => quoted = !quoted,
            '\0' if i != s.len() || quoted => return Err("Check the quotation marks."),
            '|' | '&' | '\0' if !quoted => {
                if c == '&' {
                    if !s[i + 1..].trim().is_empty() {
                        return Err("Use & at the end of the command.");
                    }
                    background = true;
                }
                let stage = s[start..i].trim();
                let (name, arg) = stage.split_once(char::is_whitespace).unwrap_or((stage, ""));
                if !program(name) {
                    return Err("Expected a program in the pipeline.");
                }
                if stages.len() == MAX_PROCESSES {
                    return Err("Too many programs.");
                }
                let arg = arg.trim();
                let arg = arg
                    .strip_prefix('"')
                    .and_then(|a| a.strip_suffix('"'))
                    .unwrap_or(arg);
                if arg.contains('"') || arg.len() > 1024 {
                    return Err("Invalid argument.");
                }
                let arg = match name {
                    "upper" if !arg.is_empty() => return Err("Usage: upper"),
                    "upper" if !stages.is_empty() => "-",
                    "copy" if !arg.is_empty() => return Err("Usage: copy"),
                    "save" if c == '|' => return Err("Save must be last."),
                    "save" | "show" if arg.is_empty() => return Err("Enter a filename."),
                    "say" | "count" | "show" if !stages.is_empty() => {
                        return Err("This program does not read a pipe.")
                    }
                    _ => arg,
                };
                stages.push((name, arg));
                if background {
                    break;
                }
                start = i + 1;
            }
            _ => (),
        }
    }
    // A background process must not follow later changes to the shell's
    // selected disk or working directory.
    if background && stages.iter().any(|&(n, _)| matches!(n, "show" | "save")) {
        return Err("Run file commands in the foreground.");
    }
    Ok(Pipeline { stages, background })
}
