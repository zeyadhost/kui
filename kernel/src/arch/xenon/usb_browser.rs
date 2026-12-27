//! Read-only Terminal commands. No disk writes or implicit program execution.
use super::fat32::{Media, Result, Volume};
use alloc::{boxed::Box, collections::VecDeque, format, string::String, vec::Vec};

pub struct Browser {
    media: Option<Box<dyn Media>>,
    cwd: String,
    pending: VecDeque<String>,
}

impl Browser {
    pub fn new(media: Option<Box<dyn Media>>) -> Self {
        Self {
            media,
            cwd: "/".into(),
            pending: VecDeque::new(),
        }
    }

    pub fn command(&mut self, command: &str, cols: usize, output: &mut Vec<String>) -> Result<()> {
        let (op, arg) = command.split_once(' ').unwrap_or((command, ""));
        if op == "more" {
            if self.pending.is_empty() {
                return Err("No more USB output");
            }
            self.page(output);
            return Ok(());
        }
        self.pending.clear();
        let media = self
            .media
            .as_deref_mut()
            .ok_or("No USB disk detected at boot")?;
        if op == "pwd" {
            self.line(&self.cwd.clone(), cols);
            self.page(output);
            return Ok(());
        }
        let arg = arg.trim();
        let arg = arg
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .unwrap_or(arg);
        let path = resolve(
            &self.cwd,
            if op == "cd" && arg.is_empty() {
                "/"
            } else {
                arg
            },
        )?;
        let mut volume = Volume::mount(media)?;
        match op {
            "cd" => {
                volume.list(&path)?;
                self.line(&path, cols);
                self.cwd = path;
            }
            "ls" => {
                let entries = volume.list(&path)?;
                self.line(
                    &format!("{path}  ({} items, read only)", entries.len()),
                    cols,
                );
                for e in entries {
                    let mut row = if e.directory {
                        format!("    <DIR>  {}/", e.name)
                    } else {
                        format!("{:9}  {}", e.size, e.name)
                    };
                    // An ASCII alias keeps long and non-keyboard names addressable.
                    if let Some(alias) = e.alias.filter(|a| !a.eq_ignore_ascii_case(&e.name)) {
                        row.push_str(&format!("  [{alias}]"));
                    }
                    self.line(&row, cols);
                }
            }
            "cat" => {
                if arg.is_empty() {
                    return Err("Usage: cat <file>");
                }
                let data = volume.read_file(&path)?;
                let text = core::str::from_utf8(&data).map_err(|_| "Not a UTF-8 text file")?;
                if text
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
                {
                    return Err("Not a text file");
                }
                for line in text.lines() {
                    self.line(&line.replace('\t', "    ").replace('\r', ""), cols);
                }
            }
            _ => return Err("Unknown USB command"),
        }
        self.page(output);
        Ok(())
    }

    fn line(&mut self, text: &str, cols: usize) {
        let mut chars = text.chars().peekable();
        loop {
            self.pending
                .push_back(chars.by_ref().take(cols.max(1)).collect());
            if chars.peek().is_none() {
                break;
            }
        }
    }

    fn page(&mut self, output: &mut Vec<String>) {
        // Terminal retains 400 rows. Never silently discard a long listing.
        let count = self.pending.len().min(100);
        output.extend(self.pending.drain(..count));
        if !self.pending.is_empty() {
            output.push("Type more to continue".into());
        }
    }
}

fn resolve(cwd: &str, arg: &str) -> Result<String> {
    let mut parts = Vec::new();
    let base = if arg.starts_with('/') { "" } else { cwd };
    for part in base.split('/').chain(arg.split('/')) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    let path = format!("/{}", parts.join("/"));
    if path.len() > 1024 {
        return Err("USB path is too long");
    }
    Ok(path)
}
