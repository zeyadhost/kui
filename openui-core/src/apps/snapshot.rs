use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use super::*;

impl AppRegistry {
    pub fn encode_snapshot(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend(self.generation.to_le_bytes());
        bytes.push(self.apps.len() as u8);
        for app in &self.apps {
            bytes.extend(app.revision.to_le_bytes());
            put_text(&mut bytes, &app.definition.source);
            bytes.push(app.history.len() as u8);
            for definition in &app.history {
                put_text(&mut bytes, &definition.source);
            }
            bytes.push(app.settings.len() as u8);
            for (key, value) in &app.settings {
                put_text(&mut bytes, key);
                bytes.extend(value.to_le_bytes());
            }
        }
        bytes.push(self.events.len() as u8);
        for event in &self.events {
            put_text(&mut bytes, &event.time);
            let kind = match (event.up, event.downtime_seconds) {
                (false, _) => 0,
                (true, None) => 1,
                (true, Some(_)) => 2,
            };
            bytes.push(kind);
            if let Some(seconds) = event.downtime_seconds {
                bytes.extend(seconds.to_le_bytes());
            }
        }
        if !self.viewers.is_empty() {
            bytes.extend(b"FV01");
            bytes.push(self.viewers.len() as u8);
            for v in &self.viewers {
                bytes.extend(v.id.to_le_bytes());
                for field in [&v.source, &v.volume, &v.name, &v.filter] {
                    put_text(&mut bytes, field);
                }
                bytes.extend(v.digest);
                bytes.push(v.errors as u8);
            }
        }
        bytes
    }

    pub fn decode_snapshot(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_APP_SNAPSHOT {
            return None;
        }
        let mut reader = Reader(bytes);
        let generation = u32::from_le_bytes(reader.take()?);
        let mut apps = Vec::<InstalledApp>::new();
        for _ in 0..reader.count(MAX_APPS)? {
            let revision = u32::from_le_bytes(reader.take()?);
            let current = AppCommand::parse(reader.text(MAX_APP_SOURCE)?).ok()?;
            if revision == 0 || revision > generation || apps.iter().any(|app| app.id == current.id)
            {
                return None;
            }
            let mut history = Vec::new();
            for _ in 0..reader.count(MAX_UNDO)? {
                let previous = AppCommand::parse(reader.text(MAX_APP_SOURCE)?).ok()?;
                if previous.id != current.id {
                    return None;
                }
                history.push(previous.definition);
            }
            let mut settings = BTreeMap::new();
            for _ in 0..reader.count((MAX_UNDO + 1) * MAX_FADERS)? {
                let key = reader.text(24)?;
                let value = f64::from_le_bytes(reader.take()?);
                if !(-1000.0..=1000.0).contains(&value)
                    || !valid_name(key, b'_')
                    || settings.insert(String::from(key), value).is_some()
                {
                    return None;
                }
            }
            let mut app = InstalledApp {
                id: current.id,
                definition: current.definition,
                revision,
                history,
                settings,
            };
            app.prune_settings();
            apps.push(app);
        }
        let mut events = Vec::new();
        for _ in 0..reader.count(MAX_LINK_EVENTS)? {
            let time = reader.text(32)?;
            let [kind] = reader.take()?;
            if !valid_label(time) || kind > 2 || !apps.iter().any(|app| app.id == WATCH_ID) {
                return None;
            }
            events.push(LinkEvent {
                time: time.into(),
                up: kind != 0,
                downtime_seconds: if kind == 2 {
                    Some(u32::from_le_bytes(reader.take()?))
                } else {
                    None
                },
            });
        }
        let mut viewers = Vec::<FileApp>::new();
        if !reader.0.is_empty() {
            if reader.take::<4>()? != *b"FV01" {
                return None;
            }
            for _ in 0..reader.count(files::MAX_VIEWERS)? {
                let app = FileApp {
                    id: u32::from_le_bytes(reader.take()?),
                    source: reader.text(256)?.into(),
                    volume: reader.text(32)?.into(),
                    name: reader.text(64)?.into(),
                    filter: reader.text(FILTER_BYTES)?.into(),
                    digest: reader.take()?,
                    errors: match reader.take()? {
                        [0] => false,
                        [1] => true,
                        _ => return None,
                    },
                };
                if !app.valid() || app.id > generation || viewers.iter().any(|v| v.id == app.id) {
                    return None;
                }
                viewers.push(app);
            }
        }
        reader.0.is_empty().then_some(Self {
            viewers,
            apps,
            events,
            generation,
        })
    }
}

fn put_text(bytes: &mut Vec<u8>, text: &str) {
    bytes.extend((text.len() as u16).to_le_bytes());
    bytes.extend(text.as_bytes());
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, tail) = self.0.split_at_checked(N)?;
        self.0 = tail;
        head.try_into().ok()
    }

    fn count(&mut self, max: usize) -> Option<usize> {
        let [count] = self.take()?;
        let count = usize::from(count);
        (count <= max).then_some(count)
    }

    fn text(&mut self, max: usize) -> Option<&'a str> {
        let len = usize::from(u16::from_le_bytes(self.take()?));
        if len > max {
            return None;
        }
        let (head, tail) = self.0.split_at_checked(len)?;
        self.0 = tail;
        core::str::from_utf8(head).ok()
    }
}
