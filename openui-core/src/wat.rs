//! Native subset of Wat's program guard (ChloeVPin/Wat, MIT, see
//! assets/Wat-LICENSE). Parse into data only. No Runtime, host calls, VM,
//! transcript, model-written arguments or generic OpenUI click handlers.
extern crate alloc;
use crate::{parser::parse_bounded_statement, Expr};
use alloc::{format, string::String};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fix {
    Create,
    Retry,
    Correct,
    Explain,
}

impl Fix {
    pub fn tool(self) -> &'static str {
        match self {
            Self::Create => "mkdir_and_rerun",
            Self::Retry => "command_rerun",
            Self::Correct => "correct_builtin",
            Self::Explain => "none",
        }
    }
}

// Only these exact builtin invocations can be submitted to the shell. A
// directory operand is one ordinary name, never a shell fragment or a dotfile.
pub fn directory(line: &str, cwd: &str) -> Option<String> {
    let (verb, arg) = line.split_once(' ')?;
    if !matches!(verb, "cd" | "ls") {
        return None;
    }
    let (parent, name) = arg.rsplit_once('/').unwrap_or((cwd, arg));
    if !matches!(parent, "/home" | "/tmp")
        || name.is_empty()
        || name.len() > 24
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        || !name.as_bytes()[0].is_ascii_alphabetic()
        || sensitive(name)
    {
        return None;
    }
    Some(format!("{parent}/{name}"))
}

pub fn correction(line: &str) -> Option<&'static str> {
    Some(match line {
        "sl" | "lss" => "ls",
        "pdw" | "pws" => "pwd",
        "jbos" | "job" => "jobs",
        "hlep" | "hepl" => "help",
        "sp" => "ps",
        _ => return None,
    })
}

fn sensitive(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "pass",
        "token",
        "secret",
        "key",
        "vault",
        "monid",
        "nebius",
        "gateway",
        "wifi",
        "credential",
        "sk-",
        "ghp_",
        "auth",
        "private",
        "env",
        "ssh",
    ]
    .iter()
    .any(|s| lower.contains(s))
}

pub struct Facts {
    pub verb: &'static str,
    pub status: u8,
    pub diagnostic: &'static str,
}

impl Facts {
    // Positive projection, not replacement of known token formats. Even
    // arbitrary compiler text, file contents and unknown commands stay local.
    pub fn new(line: &str, status: u8, tail: &str) -> Self {
        let name = line.split_ascii_whitespace().next().unwrap_or("");
        let verb = [
            "cd", "ls", "pwd", "jobs", "fg", "bg", "cat", "cp", "mv", "mkdir", "tcc", "pkg",
            "grep", "mount", "edit", "print", "sleep", "fetch",
        ]
        .into_iter()
        .find(|s| *s == name)
        .unwrap_or("other");
        let diagnostic = tail
            .lines()
            .rev()
            .find_map(|s| {
                let s = s.trim();
                [
                    "No such directory or permission denied",
                    "Cannot read working directory",
                    "Command not found. Try ls /bin.",
                    "Cannot open redirection",
                    "Unexpected arguments",
                    "No such shell job",
                    "Eight jobs already active",
                    "Check /home disk, open files and mount state",
                    "Pipes, redirection and & require external programs",
                ]
                .into_iter()
                .find(|known| *known == s)
                .or_else(|| {
                    [
                        "No such file or directory",
                        "Permission denied",
                        "File exists",
                        "Is a directory",
                        "Not a directory",
                        "No space left on device",
                        "undefined symbol",
                        "include file",
                        "syntax error",
                        "invalid option",
                    ]
                    .into_iter()
                    .find(|known| s.contains(known))
                })
            })
            .unwrap_or("Output withheld");
        Self {
            verb,
            status,
            diagnostic,
        }
    }

    pub fn prompt(&self, fix: Fix) -> String {
        format!(
            "Command family: {}\nExit: {}\nDiagnostic: {}\nAllowed tool: {}",
            self.verb,
            self.status,
            self.diagnostic,
            fix.tool()
        )
    }
}

#[derive(Default)]
pub struct Card {
    pub title: String,
    pub why: String,
    pub tip: String,
    seen: u8,
}

fn reference(e: &Expr, name: &str) -> bool {
    matches!(e, Expr::Ident(id) if id == name)
}
fn single(e: &Expr, name: &str) -> bool {
    matches!(e, Expr::Array(a) if matches!(a.as_slice(), [item] if reference(item, name)))
}
fn literal(e: &Expr, max: usize) -> Option<&str> {
    match e {
        Expr::Str(s)
            if !s.trim().is_empty()
                && s.len() <= max
                && s.bytes().all(|c| (32..127).contains(&c)) =>
        {
            Some(s)
        }
        _ => None,
    }
}

impl Card {
    // Each slot is unique. The full closed graph must be present before
    // any button is enabled, even if the title is already on the screen.
    pub fn push(&mut self, line: &str, fix: Fix) -> Option<()> {
        if line.len() > 384 || !line.is_ascii() {
            return None;
        }
        let stmt = parse_bounded_statement(line).ok()?;
        if stmt.is_var {
            return None;
        }
        let Expr::Call { name, args } = stmt.expr else {
            return None;
        };
        let bit = match (stmt.name.as_str(), name.as_str(), args.as_slice()) {
            ("root", "Screen", [cards]) if single(cards, "card") => 1,
            ("card", "FixCard", [title, why, tips, buttons])
                if single(tips, "tip")
                    && (if fix == Fix::Explain {
                        matches!(buttons, Expr::Array(a) if a.is_empty())
                    } else {
                        single(buttons, "button")
                    }) =>
            {
                self.title = literal(title, 34)?.into();
                self.why = literal(why, 122)?.into();
                2
            }
            ("tip", "Text", [text]) => {
                self.tip = literal(text, 100)?.into();
                4
            }
            ("change", "Mutation", [tool])
                if fix != Fix::Explain && literal(tool, 24)? == fix.tool() =>
            {
                8
            }
            ("button", "ActionButton", [Expr::Action(a)])
                if fix != Fix::Explain
                    && a.name == "Run"
                    && matches!(a.args.as_slice(), [id] if reference(id, "change")) =>
            {
                16
            }
            _ => return None,
        };
        if self.seen & bit != 0 {
            return None;
        }
        self.seen |= bit;
        Some(())
    }
    pub fn complete(&self, fix: Fix) -> bool {
        self.seen == if fix == Fix::Explain { 7 } else { 31 }
    }
}

pub fn sample(fix: Fix, facts: &Facts) -> Card {
    let (title, why, tip) = match fix {
        Fix::Create => ("That folder is missing", "The parent exists. This folder does not. Create it before trying the same command again.", "mkdir creates a directory. cd enters it, and ls lists its contents."),
        Fix::Retry => ("Try the directory again", "The folder exists now. Retry the original command to check whether you can access it.", "A folder can exist even when its permissions keep you out."),
        Fix::Correct => ("A slip at the prompt", "The shell did not recognize that command. Check the spelling of the built-in below.", "Type help at the prompt to see the available built-ins."),
        Fix::Explain if facts.verb == "tcc" => ("Compilation stopped", "Look for the first compiler diagnostic in Terminal. Later errors can follow from that one.", "Use /help in Run for a diagnostic you choose to share. Wat sends no source."),
        Fix::Explain if matches!(facts.verb, "fg" | "bg" | "jobs") => ("Check the job number", "The shell needs the ID of a job it still owns. A completed job leaves the list.", "Use jobs to see the current list. Wat never stops a process."),
        Fix::Explain if matches!(facts.verb, "cd" | "ls" | "cat" | "edit") => ("Check the path", "Check the spelling, parent folder and permissions. Wat cannot safely change this path.", "Use pwd to see where a relative path starts."),
        _ => ("The command stopped", "Read the last diagnostic in Terminal. Wat has no approved repair for this command.", "Check the command name and arguments. Use help for shell built-ins."),
    };
    let mut c = Card::default();
    let buttons = if fix == Fix::Explain {
        "[]"
    } else {
        "[button]"
    };
    let _ = c.push("root = Screen([card])", fix);
    let _ = c.push(
        &format!("card = FixCard(\"{title}\", \"{why}\", [tip], {buttons})"),
        fix,
    );
    let _ = c.push(&format!("tip = Text(\"{tip}\")"), fix);
    if fix != Fix::Explain {
        let _ = c.push(&format!("change = Mutation(\"{}\")", fix.tool()), fix);
        let _ = c.push("button = ActionButton(@Run(change))", fix);
    }
    c
}
