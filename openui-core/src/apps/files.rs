//! File capabilities are supplied by the picker, never by the OpenUI definition.
use super::*;
use crate::viewer::Viewer;
use sha2::{Digest, Sha256};

pub(super) const MAX_VIEWERS: usize = 4;
pub const FILTER_BYTES: usize = 80;
#[derive(Clone)]
pub struct FileApp {
    pub(super) id: u32,
    pub(super) source: String,
    pub(super) volume: String,
    pub(super) name: String,
    pub(super) digest: [u8; 32],
    pub(super) filter: String,
    pub(super) errors: bool,
}

impl FileApp {
    pub fn id(&self) -> u32 {
        self.id
    }
    pub fn definition(&self) -> Viewer {
        Viewer::parse(&self.source).expect("validated viewer")
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn volume(&self) -> &str {
        &self.volume
    }
    pub fn filter(&self) -> &str {
        &self.filter
    }
    pub fn errors(&self) -> bool {
        self.errors
    }

    pub(super) fn valid(&self) -> bool {
        self.id != 0
            && self.source.len() <= 256
            && self.volume.len() == 32
            && self.volume.bytes().all(|c| c.is_ascii_hexdigit())
            && self.name.len() <= 64
            && self
                .name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            && self.filter.len() <= FILTER_BYTES
            && !self.filter.chars().any(char::is_control)
            && Viewer::parse(&self.source).is_ok_and(|v| {
                (!self.errors || v.errors)
                    && if v.csv {
                        self.name.ends_with(".csv")
                    } else {
                        self.name.ends_with(".log")
                    }
            })
    }

    // There is deliberately no caller-supplied path.
    pub fn open(
        &self,
        volume: &str,
        read: impl FnOnce(&str) -> Result<String, &'static str>,
    ) -> Result<String, &'static str> {
        if self.volume != volume {
            return Err("Different data disk");
        }
        let text = read(&self.name)?;
        if Sha256::digest(text.as_bytes())[..] != self.digest {
            return Err("File contents changed");
        }
        Ok(text)
    }
}

impl AppRegistry {
    pub fn viewers(&self) -> &[FileApp] {
        &self.viewers
    }
    pub fn viewer(&self, id: u32) -> Option<&FileApp> {
        self.viewers.iter().find(|a| a.id == id)
    }
    pub fn grant_viewer(
        &mut self,
        replace: Option<u32>,
        source: &str,
        volume: &str,
        name: &str,
        text: &str,
    ) -> Result<u32, String> {
        let generation = self.next_generation()?;
        let mut app = FileApp {
            id: replace.unwrap_or(generation),
            source: source.into(),
            volume: volume.into(),
            name: name.into(),
            digest: Sha256::digest(text.as_bytes()).into(),
            filter: String::new(),
            errors: false,
        };
        if !app.valid() {
            return Err("Invalid file or viewer definition".into());
        }
        app.definition().rows(text, "", false)?;
        if let Some(id) = replace {
            let old = self
                .viewers
                .iter_mut()
                .find(|v| v.id == id)
                .ok_or("Viewer was removed")?;
            if old.source != source {
                return Err("Viewer changed".into());
            }
            app.filter = old.filter.clone();
            app.errors = old.errors;
            *old = app;
        } else {
            if self.viewers.len() >= MAX_VIEWERS {
                return Err("Remove a viewer first".into());
            }
            self.viewers.push(app);
        }
        self.generation = generation;
        Ok(replace.unwrap_or(generation))
    }
    pub fn viewer_source(&self, id: u32) -> Option<&str> {
        Some(&self.viewer(id)?.source)
    }
    pub fn filter_viewer(&mut self, id: u32, filter: &str, errors: bool) -> Result<(), String> {
        let generation = self.next_generation()?;
        let app = self
            .viewers
            .iter_mut()
            .find(|v| v.id == id)
            .ok_or("Unknown viewer")?;
        if filter.len() > FILTER_BYTES
            || filter.chars().any(char::is_control)
            || (errors && !app.definition().errors)
        {
            return Err("Invalid filter".into());
        }
        if app.filter != filter || app.errors != errors {
            app.filter = filter.into();
            app.errors = errors;
            self.generation = generation;
        }
        Ok(())
    }
    pub fn remove_viewer(&mut self, id: u32) -> Result<(), String> {
        let generation = self.next_generation()?;
        let i = self
            .viewers
            .iter()
            .position(|v| v.id == id)
            .ok_or("Unknown viewer")?;
        self.viewers.remove(i);
        self.generation = generation;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grant_is_bound_and_scoped() {
        let mut apps = AppRegistry::default();
        let disk = "1234567890abcdef1234567890abcdef";
        let log = r#"root = FileViewer("Log viewer", Lines(), [Search(), ErrorsOnly()])"#;
        let csv = r#"root = FileViewer("CSV viewer", Csv(), [Search()])"#;
        let old = apps.encode_snapshot();
        let id = apps
            .grant_viewer(None, log, disk, "server.log", "ERROR mail")
            .unwrap();
        let other = apps
            .grant_viewer(None, csv, disk, "list.csv", "a,b\nc,d")
            .unwrap();
        apps.filter_viewer(id, "mail", true).unwrap();
        let bytes = apps.encode_snapshot();
        assert!(!bytes.windows(10).any(|w| w == b"ERROR mail"));
        let mut restored = AppRegistry::decode_snapshot(&bytes).unwrap();
        let app = restored.viewer(id).unwrap();
        assert_eq!((app.filter(), app.errors()), ("mail", true));
        assert!(app.open("another", |_| panic!()).is_err());
        assert!(app
            .open(disk, |name| {
                assert_eq!(name, "server.log");
                Ok("altered".into())
            })
            .is_err());
        assert!(app.open(disk, |_| Ok("ERROR mail".into())).is_ok());
        assert!(restored
            .grant_viewer(Some(id), csv, disk, "list.csv", "a,b\nc,d")
            .is_err());
        restored.remove_viewer(id).unwrap();
        assert!(restored.viewer(id).is_none() && restored.viewer(other).is_some());
        assert!(AppRegistry::decode_snapshot(&old)
            .unwrap()
            .viewers()
            .is_empty());
        assert!(AppRegistry::decode_snapshot(&bytes[..bytes.len() - 1]).is_none());
    }
}
