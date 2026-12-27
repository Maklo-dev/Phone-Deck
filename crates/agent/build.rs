// Links two things into the executables:
// - icon.ico, as resource 1 (Explorer, the task manager and the tray show it);
// - deck-agentw.manifest into the windowless exe, so that a registered sparse
//   package (packaging/) gives it identity (needed to read notifications).
use std::path::{Path, PathBuf};

fn main() {
    let here = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    println!("cargo:rerun-if-changed=deck-agentw.manifest");
    println!("cargo:rerun-if-changed=icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let res = Path::new(&std::env::var("OUT_DIR").unwrap()).join("icon.res");
    std::fs::write(&res, icon_resource(&std::fs::read(here.join("icon.ico")).unwrap())).unwrap();
    println!("cargo:rustc-link-arg-bins={}", res.display());
    println!("cargo:rustc-link-arg-bin=deck-agentw=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bin=deck-agentw=/MANIFESTINPUT:{}", here.join("deck-agentw.manifest").display());
}

/// The .res file rc.exe would make from `1 ICON "icon.ico"`, so building needs no Windows SDK.
fn icon_resource(ico: &[u8]) -> Vec<u8> {
    const RT_ICON: u16 = 3;
    const RT_GROUP_ICON: u16 = 14;
    let u16_at = |at: usize| u16::from_le_bytes(ico[at..at + 2].try_into().unwrap());
    let u32_at = |at: usize| u32::from_le_bytes(ico[at..at + 4].try_into().unwrap()) as usize;

    let mut res = Vec::new();
    resource(&mut res, 0, 0, &[]); // every .res file starts with an empty one
    // The group is the .ico's directory with ids of RT_ICON resources instead of file offsets.
    let mut group = ico[..6].to_vec();
    for i in 0..u16_at(4) {
        let entry = 6 + 16 * i as usize;
        let (size, offset, id) = (u32_at(entry + 8), u32_at(entry + 12), i + 1);
        resource(&mut res, RT_ICON, id, &ico[offset..offset + size]);
        group.extend_from_slice(&ico[entry..entry + 12]);
        group.extend_from_slice(&id.to_le_bytes());
    }
    resource(&mut res, RT_GROUP_ICON, 1, &group);
    res
}

/// One entry: a 32-byte header (sizes, type, name, flags), then the data, padded to 4 bytes.
fn resource(res: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    res.extend_from_slice(&(data.len() as u32).to_le_bytes());
    res.extend_from_slice(&32u32.to_le_bytes());
    for value in [0xFFFF, kind, 0xFFFF, id] {
        res.extend_from_slice(&value.to_le_bytes());
    }
    res.extend_from_slice(&[0; 4]); // data version
    res.extend_from_slice(&(if kind == 0 { 0u16 } else { 0x1010 }).to_le_bytes()); // moveable, discardable
    res.extend_from_slice(&[0; 10]); // language, version, characteristics
    res.extend_from_slice(data);
    res.resize(res.len().next_multiple_of(4), 0);
}
