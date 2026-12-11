//! Named desktop palettes and their bounded undo history.

use alloc::string::String;
use alloc::vec::Vec;

use crate::eval::parse_hex_color;
use crate::parser::{parse_bounded_statement, starts_root_call};
use crate::Expr;

pub const MAX_THEME_SOURCE: usize = 512;
const MAX_NAME: usize = 32;
const MAX_UNDO: usize = 4;
pub const MAX_THEME_SNAPSHOT: usize = 5 + (1 + MAX_UNDO) * (1 + MAX_NAME + 16);

pub fn starts_theme_command(line: &str) -> bool {
    starts_root_call(line, &["DesktopTheme"])
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeDefinition {
    pub name: String,
    pub desktop: u32,
    pub surface: u32,
    pub accent: u32,
    pub text: u32,
}

impl ThemeDefinition {
    pub fn parse(source: &str) -> Result<Self, String> {
        if source.len() > MAX_THEME_SOURCE {
            return Err("Theme definition is too long".into());
        }
        let mut lines = source
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("//") && !line.starts_with('#'));
        let line = lines.next().ok_or("Missing desktop theme")?;
        if !starts_theme_command(line) || lines.next().is_some() {
            return Err("Use one DesktopTheme command".into());
        }
        let statement = parse_bounded_statement(line)?;
        let Expr::Call { args, .. } = statement.expr else {
            return Err("Expected a DesktopTheme command".into());
        };
        Self::from_args(&args)
    }

    pub(crate) fn from_args(args: &[Expr]) -> Result<Self, String> {
        let [Expr::Str(name), Expr::Str(desktop), Expr::Str(surface), Expr::Str(accent), Expr::Str(text)] =
            args
        else {
            return Err("Provide a name and four theme colors".into());
        };
        let color = |token: &str| {
            if token.len() == 7
                && token.starts_with('#')
                && token.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
            {
                if let Some(value) = parse_hex_color(token) {
                    return Ok(value);
                }
            }
            Err("Use #RRGGBB for theme colors")
        };
        let theme = Self {
            name: name.trim().into(),
            desktop: color(desktop)?,
            surface: color(surface)?,
            accent: color(accent)?,
            text: color(text)?,
        };
        theme.validate()?;
        Ok(theme)
    }

    fn validate(&self) -> Result<(), &'static str> {
        if self.name.is_empty()
            || self.name.len() > MAX_NAME
            || self.name.chars().any(char::is_control)
        {
            return Err("Use a short theme name");
        }
        if [self.desktop, self.surface, self.accent, self.text]
            .into_iter()
            .any(|color| color > 0xff_ffff)
        {
            return Err("Use #RRGGBB for theme colors");
        }
        if brightness(self.surface).abs_diff(brightness(self.text)) < 96 {
            return Err("Choose more distinct window and text colors");
        }
        Ok(())
    }

    fn encode(&self, bytes: &mut Vec<u8>) {
        bytes.push(self.name.len() as u8);
        bytes.extend(self.name.as_bytes());
        for color in [self.desktop, self.surface, self.accent, self.text] {
            bytes.extend(color.to_le_bytes());
        }
    }
}

fn brightness(color: u32) -> u32 {
    let [_, r, g, b] = color.to_be_bytes();
    (299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b)) / 1000
}

#[derive(Clone, Default)]
pub struct ThemeHistory {
    active: Option<ThemeDefinition>,
    history: Vec<Option<ThemeDefinition>>,
    generation: u32,
}

impl ThemeHistory {
    pub fn active(&self) -> Option<&ThemeDefinition> {
        self.active.as_ref()
    }

    pub fn generation(&self) -> u32 {
        self.generation
    }

    pub fn set(&mut self, theme: Option<ThemeDefinition>) -> Result<(), &'static str> {
        if self.active == theme {
            return Ok(());
        }
        if let Some(definition) = &theme {
            definition.validate()?;
        }
        let generation = self
            .generation
            .checked_add(1)
            .ok_or("Theme revision limit reached")?;
        if self.history.len() == MAX_UNDO {
            self.history.remove(0);
        }
        self.history
            .push(core::mem::replace(&mut self.active, theme));
        self.generation = generation;
        Ok(())
    }

    pub fn undo(&mut self) -> Result<(), &'static str> {
        let generation = self
            .generation
            .checked_add(1)
            .ok_or("Theme revision limit reached")?;
        self.active = self.history.pop().ok_or("No earlier theme")?;
        self.generation = generation;
        Ok(())
    }

    pub fn encode_snapshot(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend(self.generation.to_le_bytes());
        bytes.push(self.history.len() as u8);
        for theme in core::iter::once(&self.active).chain(&self.history) {
            match theme {
                Some(theme) => theme.encode(&mut bytes),
                None => bytes.push(0),
            }
        }
        bytes
    }

    pub fn decode_snapshot(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_THEME_SNAPSHOT {
            return None;
        }
        let (generation, rest) = bytes.split_at_checked(4)?;
        let generation = u32::from_le_bytes(generation.try_into().ok()?);
        let (&count, mut rest) = rest.split_first()?;
        if usize::from(count) > MAX_UNDO || u32::from(count) > generation {
            return None;
        }
        let active = read_theme(&mut rest)?;
        if generation == 0 && active.is_some() {
            return None;
        }
        let mut history = Vec::with_capacity(usize::from(count));
        for _ in 0..count {
            history.push(read_theme(&mut rest)?);
        }
        rest.is_empty().then_some(Self {
            active,
            history,
            generation,
        })
    }
}

fn read_theme(bytes: &mut &[u8]) -> Option<Option<ThemeDefinition>> {
    let (&len, remaining) = bytes.split_first()?;
    if len == 0 {
        *bytes = remaining;
        return Some(None);
    }
    let (name, remaining) = remaining.split_at_checked(usize::from(len))?;
    let (colors, remaining) = remaining.split_at_checked(16)?;
    let mut colors = colors
        .chunks_exact(4)
        .map(|rgb| u32::from_le_bytes(rgb.try_into().unwrap()));
    let theme = ThemeDefinition {
        name: core::str::from_utf8(name).ok()?.into(),
        desktop: colors.next()?,
        surface: colors.next()?,
        accent: colors.next()?,
        text: colors.next()?,
    };
    theme.validate().ok()?;
    *bytes = remaining;
    Some(Some(theme))
}
