//! Latest completed generated window. No boot-time execution, no credentials
//! or tool results added by the host, and no access through @ToAssistant.
use super::{HitKind, KuiOs, Rect, WindowKind};
use crate::home::{self, Tree};
use alloc::{collections::BTreeMap, string::String, vec::Vec};
use openui_core::{
    message::{Message, MESSAGE_BYTES},
    Value,
};

const DIR: &str = "/home/.kui-openui";
const LATEST: &str = "/home/.kui-openui/latest";
const TEMP: &str = "/home/.kui-openui/next";

fn private(fs: &Tree) -> home::Result<()> {
    match fs.stat(DIR, 0)? {
        (_, 0o40700, 0, 0, ..) => Ok(()),
        _ => Err(-13),
    }
}

fn store(bytes: &[u8]) -> home::Result<&'static str> {
    home::with(|fs| {
        if private(fs) == Err(-2) {
            fs.mkdir(DIR, 0o700, 0)?;
        }
        private(fs)?;
        match fs.remove(TEMP, false, 0) {
            Ok(()) | Err(-2) => {}
            Err(e) => return Err(e),
        }
        let file = fs.open(TEMP, 1 | 64 | 128, 0o600, 0)?;
        if fs.write(&file, bytes)? != bytes.len() as i64 {
            return Err(-5);
        }
        drop(file);
        fs.rename(TEMP, LATEST, 0)?;
        fs.sync()?;
        Ok(fs.status())
    })
}

fn load() -> home::Result<Vec<u8>> {
    home::with(|fs| {
        private(fs)?;
        match fs.stat(LATEST, 0)? {
            (_, 0o100600, 0, 0, n, _, 1) if n <= MESSAGE_BYTES => fs.bytes(LATEST, 0, false),
            _ => Err(-13),
        }
    })
}

#[derive(Default)]
pub(super) struct Transcript {
    pub(super) current: Option<usize>,
    saved: BTreeMap<String, Value>,
}

impl KuiOs {
    pub(super) fn save_message(&mut self, id: usize, new: bool) {
        if !new && self.transcript.current != Some(id) {
            return;
        }
        let Some(win) = self.shell.wm.windows.iter().find(|w| w.id == id) else {
            return;
        };
        if !new && win.runtime.vars == self.transcript.saved {
            return;
        }
        let result = Message::store(&win.raw_source, &win.runtime.vars)
            .and_then(|text| store(text.as_bytes()).map_err(|_| "home write failed"));
        match result {
            Ok(storage) => {
                self.transcript.current = Some(id);
                self.transcript.saved.clone_from(&win.runtime.vars);
                crate::serial_println!("[openui] message saved ({})", storage);
            }
            Err(error) => {
                self.transcript.current = None;
                self.shell.hud_status = alloc::format!("Message not saved: {error}");
                self.state.log(self.shell.hud_status.clone());
            }
        }
    }

    pub(super) fn resume_message(&mut self) -> Result<(), &'static str> {
        if self.shell.stream_target.is_some() {
            return Err("Wait for the response to finish.");
        }
        if let Some(id) = self.transcript.current {
            self.save_message(id, false);
        }
        let bytes = load().map_err(|_| "No readable OpenUI message in /home.")?;
        let text = core::str::from_utf8(&bytes).map_err(|_| "Invalid OpenUI message.")?;
        let message = Message::parse(text)?;
        let vars = message.vars()?;
        let mut win =
            self.create_window(WindowKind::OpenUi, "Resumed", Rect::new(160, 56, 540, 124));
        win.raw_source = message.source;
        win.parser
            .push_chunk(&win.raw_source)
            .and_then(|_| win.parser.finish())
            .map_err(|error| {
                self.openui_error(error);
                "Invalid stored OpenUI program. See Monitor."
            })?;
        win.runtime.hydrate(&win.parser.program, vars);
        let result = win.evaluate(&mut self.state).map_err(|error| {
            self.openui_error(error);
            "Stored OpenUI evaluation failed. See Monitor."
        })?;
        if result.root.is_none() {
            return Err("No window in the stored message.");
        }
        win.read_window_spec(&result, self.area);
        win.fit_content = true;
        let id = win.id;
        if message.complete {
            self.transcript.current = Some(id);
            self.transcript.saved.clone_from(&win.runtime.vars);
        }
        self.shell.wm.windows.push(win);
        self.shell.prompt_input.clear();
        self.shell.prompt_edit.reset(0);
        self.shell.run_feedback = None;
        self.focus(id);
        self.shell.hud_status = if message.complete {
            "Message resumed"
        } else {
            "Incomplete message"
        }
        .into();
        crate::serial_println!("[openui] message resumed");
        Ok(())
    }

    pub(super) fn poll_messages(&mut self, now_ms: u64) {
        let mut actions = Vec::new();
        for win in &mut self.shell.wm.windows {
            if win.streaming || win.stream_error.is_some() || win.kind != WindowKind::OpenUi {
                continue;
            }
            let tail = win
                .runtime
                .poll_tools(&win.parser.program, &mut self.state, now_ms);
            if !matches!(&tail, Ok(steps) if steps.is_empty()) {
                actions.push((win.id, tail));
            }
        }
        for (id, tail) in actions {
            match tail {
                Ok(steps) => self.dispatch_widget(id, HitKind::Action(steps), 0),
                Err(error) => {
                    self.openui_error(error);
                    self.fail_stream(id, alloc::format!("Error: {error}"));
                }
            }
        }
        if let Some(id) = self.transcript.current {
            self.save_message(id, false);
        }
    }
}
