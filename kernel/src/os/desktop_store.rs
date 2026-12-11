//! Two-slot desktop journal with read compatibility for the original component journals.

use alloc::string::String;
use alloc::vec::Vec;
use openui_core::apps::{AppRegistry, MAX_APP_SNAPSHOT};
use openui_core::desktop_setup::MAX_SETUP_NAME;

use crate::drivers::{
    ata::{WidgetDisk, SECTOR_SIZE},
    pci::PciDevice,
};
use openui_core::themes::{ThemeHistory, MAX_THEME_SNAPSHOT};
use openui_core::widgets::{WidgetRegistry, MAX_WIDGET_SNAPSHOT};

const VOLUME_MAGIC: &[u8] = b"kui-widget-state-v1\n";
const WIDGET_LAYOUT: Layout = Layout {
    name: "WIDGET",
    magic: b"KUIWGT01",
    slots: [1, 66],
    min_sectors: 131,
    max_payload: MAX_WIDGET_SNAPSHOT,
};
const THEME_LAYOUT: Layout = Layout {
    name: "THEME",
    magic: b"KUITHE01",
    slots: [131, 133],
    min_sectors: 135,
    max_payload: MAX_THEME_SNAPSHOT,
};
const APP_LAYOUT: Layout = Layout {
    name: "APP",
    magic: b"KUIAPP01",
    slots: [135, 195],
    min_sectors: 255,
    max_payload: MAX_APP_SNAPSHOT,
};
const SETUP_LAYOUT: Layout = Layout {
    name: "SETUP",
    magic: b"KUISET01",
    slots: [256, 384],
    min_sectors: 512,
    max_payload: 4
        + 6
        + MAX_WIDGET_SNAPSHOT
        + MAX_THEME_SNAPSHOT
        + MAX_APP_SNAPSHOT
        + 13
        + 3 * (1 + MAX_SETUP_NAME),
};
const _: () = assert!(
    MAX_WIDGET_SNAPSHOT <= 64 * SECTOR_SIZE
        && MAX_THEME_SNAPSHOT <= SECTOR_SIZE
        && MAX_APP_SNAPSHOT <= 59 * SECTOR_SIZE
        && SETUP_LAYOUT.max_payload <= 127 * SECTOR_SIZE
);

pub(super) struct SetupUndo {
    pub name: String,
    pub theme_revision: Option<u32>,
    pub app_id: String,
    pub app_revision: u32,
    pub remove_app: bool,
    pub widget_id: String,
    pub widget_revision: u32,
}

#[derive(Default)]
pub(super) struct SavedDesktop {
    pub widgets: WidgetRegistry,
    pub themes: ThemeHistory,
    pub apps: AppRegistry,
    pub undo: Option<SetupUndo>,
}

impl SavedDesktop {
    fn decode(mut bytes: &[u8]) -> Option<Self> {
        bytes = bytes.get(4..)?; // Journal generation
        let widgets = WidgetRegistry::decode_snapshot(take_field(&mut bytes)?)?;
        let themes = ThemeHistory::decode_snapshot(take_field(&mut bytes)?)?;
        let apps = AppRegistry::decode_snapshot(take_field(&mut bytes)?)?;
        let undo = if bytes.is_empty() {
            None
        } else {
            let theme_revision = take_u32(&mut bytes)?;
            let app_revision = take_u32(&mut bytes)?;
            let widget_revision = take_u32(&mut bytes)?;
            let (&remove_app, tail) = bytes.split_first()?;
            bytes = tail;
            let name = take_label(&mut bytes)?;
            let app_id = take_label(&mut bytes)?;
            let widget_id = take_label(&mut bytes)?;
            if !bytes.is_empty() || remove_app > 1 || app_revision == 0 || widget_revision == 0 {
                return None;
            }
            Some(SetupUndo {
                name,
                theme_revision: (theme_revision != 0).then_some(theme_revision),
                app_id,
                app_revision,
                remove_app: remove_app != 0,
                widget_id,
                widget_revision,
            })
        };
        Some(Self {
            widgets,
            themes,
            apps,
            undo,
        })
    }
}

pub(super) enum DesktopSave<'a> {
    Widgets(&'a WidgetRegistry),
    Theme(&'a ThemeHistory),
    Apps(&'a AppRegistry),
    Setup(DesktopView<'a>),
}

pub(super) struct DesktopView<'a> {
    pub widgets: &'a WidgetRegistry,
    pub themes: &'a ThemeHistory,
    pub apps: &'a AppRegistry,
    pub undo: Option<&'a SetupUndo>,
}

impl DesktopView<'_> {
    fn encode(&self, generation: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend(generation.to_le_bytes());
        for part in [
            self.widgets.encode_snapshot(),
            self.themes.encode_snapshot(),
            self.apps.encode_snapshot(),
        ] {
            bytes.extend((part.len() as u16).to_le_bytes());
            bytes.extend(part);
        }
        if let Some(undo) = self.undo {
            bytes.extend(undo.theme_revision.unwrap_or(0).to_le_bytes());
            bytes.extend(undo.app_revision.to_le_bytes());
            bytes.extend(undo.widget_revision.to_le_bytes());
            bytes.push(u8::from(undo.remove_app));
            for label in [&undo.name, &undo.app_id, &undo.widget_id] {
                bytes.push(label.len() as u8);
                bytes.extend(label.as_bytes());
            }
        }
        bytes
    }
}

fn take_field<'a>(bytes: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (length, tail) = bytes.split_at_checked(2)?;
    let len = u16::from_le_bytes(length.try_into().ok()?) as usize;
    let (field, tail) = tail.split_at_checked(len)?;
    *bytes = tail;
    Some(field)
}

fn take_u32(bytes: &mut &[u8]) -> Option<u32> {
    let (value, tail) = bytes.split_at_checked(4)?;
    *bytes = tail;
    Some(u32::from_le_bytes(value.try_into().ok()?))
}

fn take_label(bytes: &mut &[u8]) -> Option<String> {
    let (&len, tail) = bytes.split_first()?;
    if !(1..=MAX_SETUP_NAME).contains(&usize::from(len)) {
        return None;
    }
    let (label, tail) = tail.split_at_checked(len.into())?;
    *bytes = tail;
    Some(core::str::from_utf8(label).ok()?.into())
}

pub(super) struct DesktopStore {
    disk: WidgetDisk,
    widgets: Option<Journal>,
    themes: Option<Journal>,
    apps: Option<Journal>,
    setup: Option<Journal>,
}

impl DesktopStore {
    pub fn open(devices: &[PciDevice]) -> Result<Option<(Self, SavedDesktop)>, &'static str> {
        let Some(mut disk) = WidgetDisk::probe(devices) else {
            return Ok(None);
        };
        let mut volume = [0; SECTOR_SIZE];
        disk.read(0, &mut volume)?;
        if !volume.starts_with(VOLUME_MAGIC) || disk.sectors() < WIDGET_LAYOUT.min_sectors {
            return Err("Unrecognized desktop state disk");
        }

        let (setup, saved) = Self::load_optional(&mut disk, SETUP_LAYOUT, SavedDesktop::decode);
        if setup
            .as_ref()
            .is_some_and(|journal| journal.active_slot.is_some())
        {
            return Ok(Some((
                Self {
                    disk,
                    setup,
                    widgets: None,
                    themes: None,
                    apps: None,
                },
                saved,
            )));
        }
        let (widgets, registry) =
            Journal::load(&mut disk, WIDGET_LAYOUT, WidgetRegistry::decode_snapshot);
        let (themes, history) =
            Self::load_optional(&mut disk, THEME_LAYOUT, ThemeHistory::decode_snapshot);
        let (apps, installed) =
            Self::load_optional(&mut disk, APP_LAYOUT, AppRegistry::decode_snapshot);
        Ok(Some((
            Self {
                disk,
                widgets: Some(widgets),
                themes,
                apps,
                setup,
            },
            SavedDesktop {
                widgets: registry,
                themes: history,
                apps: installed,
                undo: None,
            },
        )))
    }

    fn load_optional<T: Default>(
        disk: &mut WidgetDisk,
        layout: Layout,
        decode: fn(&[u8]) -> Option<T>,
    ) -> (Option<Journal>, T) {
        if disk.sectors() < layout.min_sectors {
            return (None, T::default());
        }
        let (journal, saved) = Journal::load(disk, layout, decode);
        (Some(journal), saved)
    }

    pub fn save<'a>(
        &mut self,
        change: DesktopSave<'a>,
        mut current: DesktopView<'a>,
    ) -> Result<(), &'static str> {
        if self.setup.as_ref().is_some_and(|journal| journal.uncertain) {
            return Err("Desktop save outcome is unknown. Restart before saving again.");
        }
        if let DesktopSave::Setup(next) = change {
            return self.save_setup(next);
        }
        if self
            .setup
            .as_ref()
            .is_some_and(|journal| journal.active_slot.is_some())
        {
            match change {
                DesktopSave::Widgets(next) => current.widgets = next,
                DesktopSave::Theme(next) => current.themes = next,
                DesktopSave::Apps(next) => current.apps = next,
                DesktopSave::Setup(_) => unreachable!(),
            }
            return self.save_setup(current);
        }
        let (journal, generation, payload) = match change {
            DesktopSave::Widgets(next) => {
                (&mut self.widgets, next.generation(), next.encode_snapshot())
            }
            DesktopSave::Theme(next) => {
                (&mut self.themes, next.generation(), next.encode_snapshot())
            }
            DesktopSave::Apps(next) => (&mut self.apps, next.generation(), next.encode_snapshot()),
            DesktopSave::Setup(_) => unreachable!(),
        };
        journal
            .as_mut()
            .ok_or("Desktop state disk is too small")?
            .save(&mut self.disk, generation, &payload)
    }

    fn save_setup(&mut self, next: DesktopView) -> Result<(), &'static str> {
        let journal = self
            .setup
            .as_mut()
            .ok_or("Desktop setups need a 256 KiB state disk")?;
        let generation = journal
            .generation
            .checked_add(1)
            .ok_or("Desktop revision limit reached")?;
        journal.save(&mut self.disk, generation, &next.encode(generation))
    }
}

struct Layout {
    name: &'static str,
    magic: &'static [u8; 8],
    slots: [u32; 2],
    min_sectors: u32,
    max_payload: usize,
}

struct Journal {
    layout: Layout,
    active_slot: Option<usize>,
    generation: u32,
    writable: bool,
    uncertain: bool,
}

impl Journal {
    fn load<T: Default>(
        disk: &mut WidgetDisk,
        layout: Layout,
        decode: fn(&[u8]) -> Option<T>,
    ) -> (Self, T) {
        let mut journal = Self {
            layout,
            active_slot: None,
            generation: 0,
            writable: true,
            uncertain: false,
        };
        let mut current = T::default();
        for (slot, start) in journal.layout.slots.into_iter().enumerate() {
            match journal.read_slot(disk, start, decode) {
                Ok(Slot::Valid(saved, value)) if saved > journal.generation => {
                    current = value;
                    journal.generation = saved;
                    journal.active_slot = Some(slot);
                }
                Ok(Slot::Invalid) => {
                    crate::serial_println!(
                        "[kui] [{}] Ignoring incomplete or corrupt save in slot {}",
                        journal.layout.name,
                        slot
                    );
                }
                Err(error) => {
                    journal.writable = false;
                    crate::serial_println!(
                        "[kui] [{}] Could not read save slot {}: {}",
                        journal.layout.name,
                        slot,
                        error
                    );
                }
                _ => {}
            }
        }
        (journal, current)
    }

    fn save(
        &mut self,
        disk: &mut WidgetDisk,
        generation: u32,
        payload: &[u8],
    ) -> Result<(), &'static str> {
        if self.uncertain {
            return Err("Save outcome is unknown. Restart before saving again.");
        }
        if !self.writable {
            return Err("Journal is read-only after a disk read error");
        }
        if payload.len() > self.layout.max_payload {
            return Err("Save exceeds disk slot size");
        }
        let slot = self.active_slot.map_or(0, |slot| 1 - slot);
        let start = self.layout.slots[slot];
        for (offset, chunk) in payload.chunks(SECTOR_SIZE).enumerate() {
            let mut sector = [0; SECTOR_SIZE];
            sector[..chunk.len()].copy_from_slice(chunk);
            disk.write(start + 1 + offset as u32, &sector)?;
        }
        disk.flush()?;

        // Publish the header only after the inactive slot's payload is durable.
        let mut header = [0; SECTOR_SIZE];
        header[..8].copy_from_slice(self.layout.magic);
        header[8..12].copy_from_slice(&generation.to_le_bytes());
        header[12..16].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        let checksum = crc32(&header[..16], payload);
        header[16..20].copy_from_slice(&checksum.to_le_bytes());
        if let Err(error) = disk.write(start, &header).and_then(|()| disk.flush()) {
            self.uncertain = true;
            return Err(error);
        }
        self.active_slot = Some(slot);
        self.generation = generation;
        Ok(())
    }

    fn read_slot<T>(
        &self,
        disk: &mut WidgetDisk,
        start: u32,
        decode: fn(&[u8]) -> Option<T>,
    ) -> Result<Slot<T>, &'static str> {
        let mut sector = [0; SECTOR_SIZE];
        disk.read(start, &mut sector)?;
        if sector.iter().all(|&byte| byte == 0) {
            return Ok(Slot::Empty);
        }
        if !sector.starts_with(self.layout.magic) {
            return Ok(Slot::Invalid);
        }
        let mut header = [0; 16];
        header.copy_from_slice(&sector[..16]);
        let generation = u32::from_le_bytes(header[8..12].try_into().unwrap());
        let len = u32::from_le_bytes(header[12..16].try_into().unwrap()) as usize;
        let checksum = u32::from_le_bytes(sector[16..20].try_into().unwrap());
        if generation == 0 || !(4..=self.layout.max_payload).contains(&len) {
            return Ok(Slot::Invalid);
        }

        let mut payload = Vec::with_capacity(len);
        for offset in 0..len.div_ceil(SECTOR_SIZE) {
            disk.read(start + 1 + offset as u32, &mut sector)?;
            let remaining = len - payload.len();
            payload.extend_from_slice(&sector[..remaining.min(SECTOR_SIZE)]);
        }
        if crc32(&header, &payload) == checksum && payload[..4] == header[8..12] {
            if let Some(value) = decode(&payload) {
                return Ok(Slot::Valid(generation, value));
            }
        }
        Ok(Slot::Invalid)
    }
}

enum Slot<T> {
    Empty,
    Invalid,
    Valid(u32, T),
}

fn crc32(header: &[u8], payload: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in header.iter().chain(payload) {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}
