//! Terminal starts on the read-only boot drive. Only an explicit volume
//! selection exposes the journalled data partition.
use super::fat32::write::{Action, Data, Plan};
use super::fat32::{Media, Result, Volume};
use alloc::{boxed::Box, collections::VecDeque, format, string::String, vec::Vec};

pub struct Browser {
    media: Option<Box<dyn Media>>,
    cwd: String,
    data: bool,
    confirmation: Option<Plan>,
    pending: VecDeque<String>,
}

impl Browser {
    pub fn new(media: Option<Box<dyn Media>>) -> Self {
        Self {
            media,
            data: false,
            confirmation: None,
            cwd: "/".into(),
            pending: VecDeque::new(),
        }
    }

    pub fn prompt(&self) -> String {
        if self.media.is_none() {
            return "xenon $ ".into();
        }
        let volume = if self.data { "data" } else { "boot" };
        format!("{volume}:{} $ ", self.cwd)
    }

    pub fn cancel(&mut self) {
        self.confirmation = None;
    }

    pub(super) fn read_file(&mut self, path: &str) -> Result<Vec<u8>> {
        let path = resolve(&self.cwd, path)?;
        let media = self
            .media
            .as_deref_mut()
            .ok_or("No USB disk detected at boot")?;
        if self.data {
            Volume::mount(&mut Data::open(media, false)?)?.read_file(&path)
        } else {
            Volume::mount(media)?.read_file(&path)
        }
    }

    fn writable_root(&mut self) -> Result<&mut (dyn Media + 'static)> {
        if !self.data || self.cwd != "/" {
            return Err("Read-only disk");
        }
        self.media
            .as_deref_mut()
            .ok_or("No USB disk detected at boot")
    }

    pub(super) fn check_create(&mut self, name: &str) -> Result<()> {
        Data::open(self.writable_root()?, false)?.plan(name, Action::Create)?;
        Ok(())
    }

    pub(super) fn create_file(&mut self, name: &str, bytes: &[u8]) -> Result<()> {
        let media = self.writable_root()?;
        let plan = Data::open(media, false)?.plan(name, Action::Write(bytes))?;
        // Another process or the terminal may have created this name or
        // its DOS alias since open. Never approve a replacement here.
        if plan.confirmation.is_some() {
            return Err("File already exists");
        }
        plan.commit(media)
    }

    pub fn command(&mut self, command: &str, cols: usize, output: &mut Vec<String>) -> Result<()> {
        let pending = self.confirmation.take();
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
        let arg = arg.trim();
        match op {
            "use" => {
                self.data = false;
                self.cwd = "/".into();
                match arg {
                    "boot" => output.push("Boot volume (read only)".into()),
                    "data" => {
                        Data::open(media, true)?;
                        self.data = true;
                        output.push("KUI_DATA selected. Boot volume stays read only.".into());
                    }
                    _ => return Err("Usage: use boot or use data"),
                }
                return Ok(());
            }
            "cancel" => {
                output.push("Cancelled".into());
                return Ok(());
            }
            "confirm" if arg.is_empty() => {
                pending.ok_or("No pending change")?.commit(media)?;
                output.push("Saved to KUI_DATA".into());
                return Ok(());
            }
            "create" | "write" | "rename" | "rm" => {
                if !self.data {
                    return Err("Read only. Select KUI_DATA with use data first.");
                }
                if self.cwd != "/" {
                    return Err("Only the root of KUI_DATA is writable");
                }
                let (name, rest) = argument(arg)?;
                let action = match op {
                    "create" if rest.is_empty() => Action::Create,
                    "write" if !rest.is_empty() => Action::Write(rest.as_bytes()),
                    "rm" if rest.is_empty() => Action::Delete,
                    "rename" => {
                        let (new, extra) = argument(rest)?;
                        if !extra.is_empty() {
                            return Err("Usage: rename <old> <new>");
                        }
                        Action::Rename(new)
                    }
                    _ => return Err("Check arguments. Quote names containing spaces."),
                };
                let plan = Data::open(media, false)?.plan(name, action)?;
                if let Some(question) = &plan.confirmation {
                    self.line(question, cols);
                    self.line("Type confirm or cancel.", cols);
                    self.page(output);
                    self.confirmation = Some(plan);
                } else {
                    plan.commit(media)?;
                    output.push("Saved to KUI_DATA".into());
                }
                return Ok(());
            }
            _ => {}
        }
        if op == "pwd" {
            self.line(&self.cwd.clone(), cols);
            self.page(output);
            return Ok(());
        }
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
        let mut data;
        let disk: &mut dyn Media = if self.data {
            data = Data::open(media, false)?;
            &mut data
        } else {
            media
        };
        let mut volume = Volume::mount(disk)?;
        match op {
            "cd" => {
                volume.list(&path)?;
                self.line(&path, cols);
                self.cwd = path;
            }
            "ls" => {
                let entries = volume.list(&path)?;
                self.line(
                    &format!(
                        "{path}  ({} {}, {})",
                        entries.len(),
                        if entries.len() == 1 { "item" } else { "items" },
                        if self.data { "KUI_DATA" } else { "read only" }
                    ),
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
        // Page long listings before they can fill terminal scrollback.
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

fn argument(arg: &str) -> Result<(&str, &str)> {
    if let Some(quoted) = arg.strip_prefix('"') {
        let (name, tail) = quoted.split_once('"').ok_or("Unclosed quote")?;
        if !tail.is_empty() && !tail.starts_with(' ') {
            return Err("Expected space after quote");
        }
        Ok((name, tail.trim_start()))
    } else {
        let (name, tail) = arg.split_once(' ').unwrap_or((arg, ""));
        Ok((name, tail.trim_start()))
    }
}
