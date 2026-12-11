use alloc::string::String;
use alloc::vec::Vec;

use super::{
    Definition, InstalledWidget, WidgetCommand, WidgetRegistry, MAX_UNDO, MAX_WIDGETS,
    MAX_WIDGET_SOURCE,
};

// Generation, number of widgets, then each widget's revision, source and history.
// A zero-length history source marks the revision before the widget was installed.
pub const MAX_WIDGET_SNAPSHOT: usize =
    5 + MAX_WIDGETS * (5 + (1 + MAX_UNDO) * (2 + MAX_WIDGET_SOURCE));

impl WidgetRegistry {
    pub fn encode_snapshot(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend(self.last_revision.to_le_bytes());
        bytes.push(self.entries.len() as u8);
        for widget in &self.entries {
            bytes.extend(widget.revision.to_le_bytes());
            write_definition(&mut bytes, Some(&widget.definition));
            bytes.push(widget.history.len() as u8);
            for previous in &widget.history {
                write_definition(&mut bytes, previous.as_ref());
            }
        }
        bytes
    }

    pub fn decode_snapshot(mut bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_WIDGET_SNAPSHOT {
            return None;
        }
        let last_revision = read_u32(&mut bytes)?;
        let count = usize::from(read(&mut bytes, 1)?[0]);
        if count > MAX_WIDGETS {
            return None;
        }
        let mut entries = Vec::<InstalledWidget>::with_capacity(count);
        for _ in 0..count {
            let revision = read_u32(&mut bytes)?;
            let (id, definition) = read_definition(&mut bytes)??;
            if revision == 0
                || revision > last_revision
                || entries
                    .iter()
                    .any(|widget| widget.id == id || widget.revision == revision)
            {
                return None;
            }
            let history_len = usize::from(read(&mut bytes, 1)?[0]);
            if history_len > MAX_UNDO {
                return None;
            }
            let mut history = Vec::with_capacity(history_len);
            for index in 0..history_len {
                match read_definition(&mut bytes)? {
                    Some((previous_id, previous)) if previous_id == id => {
                        history.push(Some(previous))
                    }
                    None if index == 0 => history.push(None),
                    _ => return None,
                }
            }
            entries.push(InstalledWidget {
                id,
                revision,
                value: "--".into(),
                definition,
                history,
            });
        }
        bytes.is_empty().then_some(Self {
            entries,
            last_revision,
        })
    }
}

fn write_definition(bytes: &mut Vec<u8>, definition: Option<&Definition>) {
    let source = definition.map_or("", |definition| definition.source.as_str());
    bytes.extend((source.len() as u16).to_le_bytes());
    bytes.extend(source.as_bytes());
}

fn read_definition(bytes: &mut &[u8]) -> Option<Option<(String, Definition)>> {
    let len = usize::from(u16::from_le_bytes(read(bytes, 2)?.try_into().ok()?));
    if len == 0 {
        return Some(None);
    }
    if len > MAX_WIDGET_SOURCE {
        return None;
    }
    let source = core::str::from_utf8(read(bytes, len)?).ok()?;
    let command = WidgetCommand::parse(source).ok()?;
    Some(Some((command.id, command.definition?)))
}

fn read_u32(bytes: &mut &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(read(bytes, 4)?.try_into().ok()?))
}

fn read<'a>(bytes: &mut &'a [u8], len: usize) -> Option<&'a [u8]> {
    let (prefix, remaining) = bytes.split_at_checked(len)?;
    *bytes = remaining;
    Some(prefix)
}
