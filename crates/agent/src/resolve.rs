//! DaVinci Resolve's own keyboard shortcuts. Its deck buttons name a Resolve
//! command ("editBladeRazor", "workspacePrimaryWorkspaceColor"...) and press the
//! keys Resolve has for it: a custom keyboard preset, or shortcuts changed later,
//! need no change on the deck. Read on every phone connection.
//!
//! Keys, because the free Resolve cannot be scripted from another program (that
//! is Resolve Studio's): `scriptapp("Resolve")` gives nothing there.

use crate::actions::parse_hotkey;
use std::collections::HashMap;
use std::path::PathBuf;

/// Virtual-key codes of each command, modifiers first.
pub struct Keymap {
    keys: HashMap<String, Vec<u16>>,
    /// Where they come from, for the log.
    pub source: String,
}

impl Keymap {
    pub fn keys(&self, command: &str) -> Option<&[u16]> {
        self.keys.get(command).map(Vec::as_slice)
    }

    /// The active preset: a custom one from Resolve's settings, else Resolve's defaults.
    pub fn load() -> Keymap {
        let dir = std::env::var_os("APPDATA")
            .map(|a| PathBuf::from(a).join(r"Blackmagic Design\DaVinci Resolve\Preferences"));
        let read = |file: &str| dir.as_ref().and_then(|d| std::fs::read_to_string(d.join(file)).ok());
        let config = read("config.user.xml").unwrap_or_default();
        let mappings = tag(&config, "KeyboardMappings").unwrap_or_default();
        let custom = tag(&config, "CustomKeyboardPreset").unwrap_or_default();
        // -1: a preset of the user's own, kept in keyboard.preset.xml with any others.
        if mappings.trim() == "-1" && !custom.is_empty() {
            match read("keyboard.preset.xml").as_deref().and_then(|x| preset_keys(x, &custom)) {
                Some(keys) => return Keymap { keys, source: format!("Resolve's keyboard preset '{custom}'") },
                None => log!("resolve: keyboard preset '{custom}' not found or unreadable, using Resolve's default keys"),
            }
        }
        let mut keymap = Keymap::defaults();
        if !matches!(mappings.trim(), "" | "0" | "-1") {
            keymap.source = format!("Resolve's default keys (Resolve uses built-in layout {mappings}, which may differ)");
        }
        keymap
    }

    /// Resolve's own "DaVinci Resolve" layout.
    pub fn defaults() -> Keymap {
        Keymap { keys: defaults(), source: "Resolve's default keys".into() }
    }
}

/// `deck-agent --resolve`: where Resolve's keys come from and the keys of each command the
/// deck knows, next to Resolve's defaults.
pub fn describe() -> String {
    let keymap = Keymap::load();
    let defaults = Keymap::defaults();
    let mut out = format!("keys from {}\n", keymap.source);
    for (command, _) in DEFAULTS {
        let yours = keymap.keys(command).map_or("(none)".to_string(), spell);
        let default = defaults.keys(command).map_or(String::new(), spell);
        out += &format!("  {command:<36} {yours:<18} default {default}\n");
    }
    out
}

/// Virtual-key codes back to the deck's hotkey spelling: [0x11, 0x42] -> "ctrl+b".
fn spell(keys: &[u16]) -> String {
    keys.iter()
        .map(|&vk| match vk {
            0x11 => "ctrl".to_string(),
            0x10 => "shift".into(),
            0x12 => "alt".into(),
            0x5B => "win".into(),
            0x20 => "space".into(),
            0x08 => "backspace".into(),
            0x09 => "tab".into(),
            0x0D => "enter".into(),
            0x13 => "pause".into(),
            0x1B => "esc".into(),
            0x21 => "pgup".into(),
            0x22 => "pgdn".into(),
            0x23 => "end".into(),
            0x24 => "home".into(),
            0x25 => "left".into(),
            0x26 => "up".into(),
            0x27 => "right".into(),
            0x28 => "down".into(),
            0x2D => "ins".into(),
            0x2E => "del".into(),
            0x30..=0x39 | 0x41..=0x5A => ((vk as u8) as char).to_ascii_lowercase().to_string(),
            0x70..=0x87 => format!("f{}", vk - 0x6F),
            0xBA => "semicolon".into(),
            0xBB => "equals".into(),
            0xBC => "comma".into(),
            0xBD => "minus".into(),
            0xBE => "period".into(),
            0xBF => "slash".into(),
            0xC0 => "backtick".into(),
            0xDB => "lbracket".into(),
            0xDC => "backslash".into(),
            0xDD => "rbracket".into(),
            0xDE => "quote".into(),
            other => format!("0x{other:02x}"),
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// The text of `<name>...</name>`, XML escapes undone.
fn tag(xml: &str, name: &str) -> Option<String> {
    let start = xml.find(&format!("<{name}>"))? + name.len() + 2;
    let end = start + xml[start..].find(&format!("</{name}>"))?;
    let text = &xml[start..end];
    Some(
        text.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&"),
    )
}

/// Resolve's defaults ("DaVinci Resolve" layout) for the commands of the built-in tab.
const DEFAULTS: &[(&str, &str)] = &[
    ("controlPlayToggle", "space"),
    ("controlPlayReverse", "j"),
    ("controlStop", "k"),
    ("controlPlayForward", "l"),
    ("controlStepReverse", "left"),
    ("controlStepForward", "right"),
    ("controlClipPrev", "up"),
    ("controlClipNext", "down"),
    ("controlTimelineStart", "home"),
    ("controlTimelineEnd", "end"),
    ("controlLoop", "ctrl+slash"),
    ("controlMarkersPrev", "shift+up"),
    ("controlMarkersNext", "shift+down"),
    ("markIn", "i"),
    ("markOut", "o"),
    ("markMarkerAdd", "m"),
    ("editBladeRazor", "ctrl+b"),
    ("editBlade", "b"),
    ("editPointer", "a"),
    ("editDelete", "shift+backspace"),
    ("editBackspace", "backspace"),
    ("editUndo", "ctrl+z"),
    ("editRedo", "ctrl+shift+z"),
    ("editSnapping", "n"),
    ("editLinkedSelection", "ctrl+shift+l"),
    ("editInsertOverwriteActionInsert", "f9"),
    ("editInsertOverwriteActionOverwrite", "f10"),
    ("fileSaveProject", "ctrl+s"),
    ("viewZoomSubZoomIn", "ctrl+equals"),
    ("viewZoomSubZoomOut", "ctrl+minus"),
    ("viewZoomSubZoomToFit", "shift+z"),
    ("workspaceViewerModeCinemaViewer", "ctrl+f"),
    ("workspacePrimaryWorkspaceMedia", "shift+2"),
    ("workspacePrimaryWorkspaceFirstCut", "shift+3"),
    ("workspacePrimaryWorkspaceEdit", "shift+4"),
    ("workspacePrimaryWorkspaceFusion", "shift+5"),
    ("workspacePrimaryWorkspaceColor", "shift+6"),
    ("workspacePrimaryWorkspaceAudio", "shift+7"),
    ("workspacePrimaryWorkspaceDeliver", "shift+8"),
    ("nodesAddSerial", "alt+s"),
    ("nodesAddParallel", "alt+p"),
    ("viewBypassColorGrades", "shift+d"),
    ("viewStillsStillGrab", "ctrl+alt+g"),
    ("viewSplitScreenModeOnOffToggle", "ctrl+alt+w"),
];

fn defaults() -> HashMap<String, Vec<u16>> {
    DEFAULTS.iter().filter_map(|(c, k)| Some((c.to_string(), parse_hotkey(k).ok()?))).collect()
}

/// Big-endian fields of Resolve's (Qt's QDataStream) preset blob.
struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(s)
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }

    /// A QString: byte length, then UTF-16 big-endian.
    fn text(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        let units: Vec<u16> = self.take(n)?.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        String::from_utf16(&units).ok()
    }
}

/// The commands and keys of preset `wanted` in keyboard.preset.xml. Its `PresetListBA` is
/// hex: [version][preset count], then per preset [name][byte length][data]; the data is
/// [?][entry count] and per entry [command][count of alternative shortcuts], each of
/// those a QKeySequence: [key count][keys], a key being Qt's modifiers | key code.
fn preset_keys(xml: &str, wanted: &str) -> Option<HashMap<String, Vec<u16>>> {
    let hex = tag(xml, "PresetListBA")?;
    let hex = hex.trim().as_bytes();
    let nibble = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let bytes: Vec<u8> = hex.chunks_exact(2).map(|p| Some(nibble(p[0])? << 4 | nibble(p[1])?)).collect::<Option<_>>()?;
    let mut r = Reader { b: &bytes, at: 0 };
    let _version = r.u32()?;
    for _ in 0..r.u32()?.min(1000) {
        let name = r.text()?;
        let len = r.u32()? as usize;
        let data = r.take(len)?;
        if name == wanted {
            return entries(data);
        }
    }
    None
}

fn entries(data: &[u8]) -> Option<HashMap<String, Vec<u16>>> {
    let mut r = Reader { b: data, at: 0 };
    let _ = r.u32()?;
    let mut map = HashMap::new();
    for _ in 0..r.u32()?.min(100_000) {
        let command = r.text()?;
        let mut keys = None;
        for _ in 0..r.u32()?.min(16) {
            let n = r.u32()?.min(16);
            let mut sequence = Vec::new();
            for _ in 0..n {
                sequence.push(r.u32()?);
            }
            // The first shortcut that is one key combination the deck can press (no chords).
            if keys.is_none() && sequence.len() == 1 {
                keys = qt_keys(sequence[0]);
            }
        }
        if let Some(keys) = keys {
            map.insert(command, keys);
        }
    }
    Some(map)
}

/// Qt's modifiers | key -> virtual-key codes, modifiers first. None for what has no
/// plain key on the keyboard (keypad keys, symbols that need Shift).
fn qt_keys(k: u32) -> Option<Vec<u16>> {
    if k & 0x2000_0000 != 0 {
        return None; // the keypad
    }
    let mut keys = Vec::new();
    for (bit, vk) in [(0x0400_0000, 0x11), (0x0200_0000, 0x10), (0x0800_0000, 0x12), (0x1000_0000, 0x5B)] {
        if k & bit != 0 {
            keys.push(vk);
        }
    }
    let code = k & 0x01FF_FFFF;
    keys.push(match code {
        0x20 => 0x20,
        0x30..=0x39 | 0x41..=0x5A => code as u16,
        0x27 => 0xDE,                         // '
        0x2C => 0xBC,                         // ,
        0x2D => 0xBD,                         // -
        0x2E => 0xBE,                         // .
        0x2F => 0xBF,                         // /
        0x3B => 0xBA,                         // ;
        0x3D => 0xBB,                         // =
        0x5B => 0xDB,                         // [
        0x5C => 0xDC,                         // \
        0x5D => 0xDD,                         // ]
        0x60 => 0xC0,                         // `
        0x0100_0000 => 0x1B,                  // Esc
        0x0100_0001 => 0x09,                  // Tab
        0x0100_0003 => 0x08,                  // Backspace
        0x0100_0004 => 0x0D,                  // Return
        0x0100_0006 => 0x2D,                  // Insert
        0x0100_0007 => 0x2E,                  // Delete
        0x0100_0008 => 0x13,                  // Pause
        0x0100_0010 => 0x24,                  // Home
        0x0100_0011 => 0x23,                  // End
        0x0100_0012 => 0x25,                  // Left
        0x0100_0013 => 0x26,                  // Up
        0x0100_0014 => 0x27,                  // Right
        0x0100_0015 => 0x28,                  // Down
        0x0100_0016 => 0x21,                  // Page Up
        0x0100_0017 => 0x22,                  // Page Down
        f @ 0x0100_0030..=0x0100_0047 => 0x70 + (f - 0x0100_0030) as u16, // F1-F24
        _ => return None,
    });
    Some(keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A preset blob like Resolve writes it, in hex.
    fn blob(presets: &[(&str, &[(&str, &[&[u32]])])]) -> String {
        let text = |out: &mut Vec<u8>, s: &str| {
            let units: Vec<u8> = s.encode_utf16().flat_map(u16::to_be_bytes).collect();
            out.extend((units.len() as u32).to_be_bytes());
            out.extend(units);
        };
        let mut b = Vec::new();
        b.extend(1u32.to_be_bytes());
        b.extend((presets.len() as u32).to_be_bytes());
        for (name, commands) in presets {
            let mut data = Vec::new();
            data.extend(1u32.to_be_bytes());
            data.extend((commands.len() as u32).to_be_bytes());
            for (command, shortcuts) in *commands {
                text(&mut data, command);
                data.extend((shortcuts.len() as u32).to_be_bytes());
                for sequence in *shortcuts {
                    data.extend((sequence.len() as u32).to_be_bytes());
                    for key in *sequence {
                        data.extend(key.to_be_bytes());
                    }
                }
            }
            text(&mut b, name);
            b.extend((data.len() as u32).to_be_bytes());
            b.extend(data);
        }
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    const CTRL: u32 = 0x0400_0000;
    const SHIFT: u32 = 0x0200_0000;

    #[test]
    fn keys_come_from_the_active_preset() {
        let hex = blob(&[
            ("DaVinci Resolve2", &[("editBladeRazor", &[&[CTRL | 0x42]])]),
            (
                "Moje skróty",
                &[
                    ("editBladeRazor", &[&[0x42]]),                  // B
                    ("editUndo", &[&[0x60], &[CTRL | 0x5A]]),        // ` or Ctrl+Z: the first one
                    ("controlTimelineStart", &[&[CTRL | 0x0100_0004]]), // Ctrl+Return
                    ("viewSomething", &[&[CTRL | 0x4B, CTRL | 0x43]]), // a chord: not pressable
                    ("workspacePrimaryWorkspaceColor", &[&[SHIFT | 0x36]]),
                ],
            ),
        ]);
        let xml = format!("<?xml version=\"1.0\"?>\n<SmKeyboardPresetList>\n <PresetListBA>{hex}</PresetListBA>\n</SmKeyboardPresetList>");
        let keys = preset_keys(&xml, "Moje skróty").unwrap();
        assert_eq!(keys["editBladeRazor"], vec![0x42]);
        assert_eq!(keys["editUndo"], vec![0xC0]);
        assert_eq!(keys["controlTimelineStart"], vec![0x11, 0x0D]);
        assert_eq!(keys["workspacePrimaryWorkspaceColor"], vec![0x10, 0x36]);
        assert!(!keys.contains_key("viewSomething"));
        assert_eq!(preset_keys(&xml, "DaVinci Resolve2").unwrap()["editBladeRazor"], vec![0x11, 0x42]);
        assert!(preset_keys(&xml, "Nie ma").is_none());
    }

    #[test]
    fn settings_tags_are_read_and_unescaped() {
        let config = "<Prefs><KeyboardMappings>-1</KeyboardMappings><CustomKeyboardPreset>A &amp; B</CustomKeyboardPreset></Prefs>";
        assert_eq!(tag(config, "KeyboardMappings").as_deref(), Some("-1"));
        assert_eq!(tag(config, "CustomKeyboardPreset").as_deref(), Some("A & B"));
        assert_eq!(tag(config, "Missing"), None);
    }

    #[test]
    fn defaults_all_parse() {
        assert_eq!(defaults().len(), DEFAULTS.len(), "every default key spells a valid hotkey");
        // And spelled back, each reads as written.
        for (command, keys) in DEFAULTS {
            assert_eq!(spell(&parse_hotkey(keys).unwrap()), *keys, "{command}");
        }
        assert_eq!(qt_keys(0x0100_0005), None, "keypad Enter is not pressed as Return");
        assert_eq!(qt_keys(0x0100_0034), Some(vec![0x74]), "F5");
    }
}
