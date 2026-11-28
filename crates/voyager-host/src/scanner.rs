use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;
use voyager_protocol::library::{GameEntry, GameProfile, GameSource};

const IGNORED_STEAM_TITLES: &[&str] = &[
    "Steamworks Common Redistributables",
    "Steam Linux Runtime",
    "Proton",
];

/// Dynamically locates Steam via the Windows Registry and discovers installed titles across all libraries.
pub fn scan_steam_library() -> Vec<GameEntry> {
    let Some(steam_root) = detect_steam_root() else {
        return Vec::new();
    };
    scan_steam_root(&steam_root)
}

pub fn scan_steam_root(steam_root: &Path) -> Vec<GameEntry> {
    let mut library_roots = vec![steam_root.to_path_buf()];
    let vdf_path = steam_root.join("steamapps").join("libraryfolders.vdf");
    if let Ok(content) = fs::read_to_string(&vdf_path) {
        for extra in parse_library_folders_vdf(&content) {
            if !library_roots.contains(&extra) {
                library_roots.push(extra);
            }
        }
    }

    let cover_cache = steam_root.join("appcache").join("librarycache");
    let mut games = Vec::new();

    for root in library_roots {
        let steamapps = root.join("steamapps");
        let Ok(entries) = fs::read_dir(&steamapps) else {
            continue;
        };

        for entry in entries.flatten() {
            let path = entry.path();
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !file_name.starts_with("appmanifest_") || !file_name.ends_with(".acf") {
                continue;
            }
            let Ok(content) = fs::read_to_string(&path) else {
                continue;
            };
            if let Some((appid, name, installdir)) = parse_appmanifest_acf(&content) {
                if IGNORED_STEAM_TITLES.iter().any(|skip| name.contains(skip)) {
                    continue;
                }
                let game_dir = steamapps.join("common").join(&installdir);
                let cover_path = find_steam_cover(&cover_cache, &appid);
                let id = deterministic_steam_uuid(&appid);

                games.push(GameEntry {
                    id,
                    title: name,
                    source: GameSource::Steam,
                    app_id: Some(appid.clone()),
                    launch_target: format!("steam://rungameid/{appid}"),
                    working_dir: Some(game_dir.to_string_lossy().into_owned()),
                    executable_hint: Some(installdir),
                    cover_path,
                    profile: GameProfile::default(),
                });
            }
        }
    }

    games.sort_by_key(|a| a.title.to_lowercase());
    games
}

fn find_steam_cover(cover_cache: &Path, appid: &str) -> Option<String> {
    let candidates = [
        cover_cache.join(appid).join("library_600x900.jpg"),
        cover_cache.join(format!("{appid}_library_600x900.jpg")),
        cover_cache.join(appid).join("header.jpg"),
        cover_cache.join(format!("{appid}_header.jpg")),
    ];
    for c in candidates {
        if c.exists() {
            return Some(c.to_string_lossy().into_owned());
        }
    }
    None
}

fn deterministic_steam_uuid(appid: &str) -> Uuid {
    let mut bytes = [0u8; 16];
    bytes[0..4].copy_from_slice(b"VGCS");
    for (i, b) in appid.as_bytes().iter().take(12).enumerate() {
        bytes[4 + i] = *b;
    }
    Uuid::from_bytes(bytes)
}

pub fn parse_library_folders_vdf(content: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for line in content.lines() {
        if let Some((key, val)) = parse_vdf_kv(line) {
            if key.eq_ignore_ascii_case("path") && !val.is_empty() {
                paths.push(PathBuf::from(val.replace("\\\\", "\\")));
            }
        }
    }
    paths
}

pub fn parse_appmanifest_acf(content: &str) -> Option<(String, String, String)> {
    let mut appid = None;
    let mut name = None;
    let mut installdir = None;

    for line in content.lines() {
        if let Some((key, val)) = parse_vdf_kv(line) {
            match key.to_ascii_lowercase().as_str() {
                "appid" => appid = Some(val),
                "name" => name = Some(val),
                "installdir" => installdir = Some(val),
                _ => {}
            }
        }
    }

    Some((appid?, name?, installdir?))
}

fn parse_vdf_kv(line: &str) -> Option<(String, String)> {
    let mut parts = Vec::new();
    let mut in_quotes = false;
    let mut current = String::new();
    let mut chars = line.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '"' {
            if in_quotes {
                parts.push(std::mem::take(&mut current));
                in_quotes = false;
            } else {
                in_quotes = true;
            }
        } else if in_quotes {
            if c == '\\' && chars.peek() == Some(&'\\') {
                chars.next();
                current.push('\\');
            } else {
                current.push(c);
            }
        }
    }

    if parts.len() >= 2 {
        Some((parts[0].clone(), parts[1].clone()))
    } else {
        None
    }
}

#[cfg(windows)]
fn detect_steam_root() -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ,
    };

    let subkey: Vec<u16> = "Software\\Valve\\Steam\0".encode_utf16().collect();
    let val_name: Vec<u16> = "SteamPath\0".encode_utf16().collect();
    let mut hkey: HKEY = std::ptr::null_mut();

    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return fallback_steam_paths();
        }
        let mut reg_type = 0u32;
        let mut buf_bytes = 520u32;
        let mut buf = vec![0u16; (buf_bytes / 2) as usize];
        let rc = RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            std::ptr::null_mut(),
            &mut reg_type,
            buf.as_mut_ptr().cast::<u8>(),
            &mut buf_bytes,
        );
        RegCloseKey(hkey);

        if rc == 0 && reg_type == REG_SZ {
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let path = OsString::from_wide(&buf[..len]);
            let pb = PathBuf::from(path);
            if pb.exists() {
                return Some(pb);
            }
        }
    }
    fallback_steam_paths()
}

#[cfg(not(windows))]
fn detect_steam_root() -> Option<PathBuf> {
    fallback_steam_paths()
}

fn fallback_steam_paths() -> Option<PathBuf> {
    let candidates = [r"C:\Program Files (x86)\Steam", r"C:\Program Files\Steam"];
    candidates.iter().map(PathBuf::from).find(|p| p.exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_steam_vdf_and_acf_formats() {
        let vdf = r#"
        "libraryfolders"
        {
            "0"
            {
                "path"      "C:\\Program Files (x86)\\Steam"
            }
            "1"
            {
                "path"      "D:\\SteamLibrary"
            }
        }
        "#;
        let paths = parse_library_folders_vdf(vdf);
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[1], PathBuf::from(r"D:\SteamLibrary"));

        let acf = r#"
        "AppState"
        {
            "appid"         "1868140"
            "name"          "DAVE THE DIVER"
            "installdir"    "Dave the Diver"
        }
        "#;
        let parsed = parse_appmanifest_acf(acf).expect("parse acf");
        assert_eq!(parsed.0, "1868140");
        assert_eq!(parsed.1, "DAVE THE DIVER");
        assert_eq!(parsed.2, "Dave the Diver");
    }
}
