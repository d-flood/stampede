use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

use crate::config::{Font, face};

#[cfg(not(target_os = "macos"))]
const LOADABLE: [&str; 4] = ["ttf", "otf", "woff", "woff2"];

type Families = BTreeMap<String, BTreeSet<PathBuf>>;

/// The installed families, with the modification time of each directory that holds them when they were listed.
static INSTALLED: Mutex<Option<(Vec<(PathBuf, Option<SystemTime>)>, Arc<Families>)>> = Mutex::new(None);

fn installed() -> io::Result<Arc<Families>> {
    let mut installed = INSTALLED.lock().unwrap();
    if let Some((directories, families)) = &*installed
        && directories.iter().all(|(directory, at)| modified(directory) == *at)
    {
        return Ok(Arc::clone(families));
    }
    let families = Arc::new(list()?);
    let directories = directories(&families).into_iter().map(|directory| {
        let at = modified(&directory);
        (directory, at)
    });
    *installed = Some((directories.collect(), Arc::clone(&families)));
    Ok(families)
}

fn modified(directory: &Path) -> Option<SystemTime> {
    fs::metadata(directory).and_then(|metadata| metadata.modified()).ok()
}

fn roots() -> Vec<PathBuf> {
    let home = crate::home();
    let data = env::var_os("XDG_DATA_HOME").map_or_else(|| home.join(".local/share"), PathBuf::from);
    if cfg!(target_os = "macos") {
        vec![
            home.join("Library/Fonts"),
            PathBuf::from("/Library/Fonts"),
            PathBuf::from("/System/Library/Fonts"),
            data.join("fonts"),
            home.join(".fonts"),
        ]
    } else {
        vec![data.join("fonts"), home.join(".fonts"), PathBuf::from("/usr/share/fonts"), PathBuf::from("/usr/local/share/fonts")]
    }
}

/// The usual font roots and every directory below them, each directory between them and a listed font, and
/// each font's own directory, so that installing or removing a font anywhere below them changes one of their
/// modification times.
fn directories(families: &Families) -> BTreeSet<PathBuf> {
    let roots = roots();
    let mut directories = BTreeSet::new();
    for root in &roots {
        walk(root, &mut directories);
    }
    for parent in families.values().flatten().filter_map(|file| file.parent()) {
        directories.insert(parent.to_owned());
        if let Some(root) = roots.iter().find(|root| parent.starts_with(root)) {
            directories.extend(parent.ancestors().take_while(|ancestor| ancestor.starts_with(root)).map(Path::to_owned));
        }
    }
    directories
}

fn walk(directory: &Path, directories: &mut BTreeSet<PathBuf>) {
    directories.insert(directory.to_owned());
    for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            walk(&entry.path(), directories);
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn list() -> io::Result<Families> {
    let output = match std::process::Command::new("fc-list").args(["--format", "%{family[0]}\t%{file}\n"]).output() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        output => output?,
    };
    let mut families = Families::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let Some((family, file)) = line.split_once('\t') else { continue };
        let path = PathBuf::from(file);
        let extension = path.extension().and_then(|extension| extension.to_str()).unwrap_or_default().to_ascii_lowercase();
        if !family.is_empty() && LOADABLE.contains(&extension.as_str()) {
            families.entry(family.to_owned()).or_default().insert(path);
        }
    }
    Ok(families)
}

#[cfg(target_os = "macos")]
fn list() -> io::Result<Families> {
    let mut families = Families::new();
    for root in roots() {
        scan(&root, &mut families);
    }
    Ok(families)
}

#[cfg(any(target_os = "macos", test))]
fn scan(directory: &Path, families: &mut Families) {
    for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            scan(&path, families);
            continue;
        }
        let extension = path.extension().and_then(|extension| extension.to_str()).unwrap_or_default().to_ascii_lowercase();
        if matches!(extension.as_str(), "ttf" | "otf") && let Some(family) = family_name(&path) {
            families.entry(family).or_default().insert(path);
        }
    }
}

#[cfg(any(target_os = "macos", test))]
fn family_name(path: &Path) -> Option<String> {
    let data = fs::read(path).ok()?;
    let face = ttf_parser::Face::parse(&data, 0).ok()?;
    let names = face.names();
    for id in [ttf_parser::name_id::TYPOGRAPHIC_FAMILY, ttf_parser::name_id::FAMILY] {
        let mut fallback = None;
        for name in names.into_iter().filter(|name| name.name_id == id && name.is_unicode()) {
            let Some(text) = name.to_string() else { continue };
            let text = text.trim();
            if text.is_empty() || text.starts_with('.') { continue; }
            if matches!(name.language_id, 0 | 0x0409) {
                return Some(text.to_owned());
            }
            fallback.get_or_insert_with(|| text.to_owned());
        }
        if let Some(name) = fallback {
            return Some(name);
        }
    }
    None
}

pub fn families() -> io::Result<Vec<String>> {
    Ok(installed()?.keys().cloned().collect())
}

/// A family's faces, which are empty when the family is not installed.
pub fn resolve(family: &str) -> io::Result<Font> {
    let segment: String = family.bytes().map(|byte| match byte {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' => char::from(byte).to_string(),
        _ => format!("%{byte:02X}"),
    }).collect();
    let files = installed()?.get(family).cloned().unwrap_or_default();
    let faces = files.into_iter().enumerate()
        .filter_map(|(index, path)| face(path, format!("/fonts/system/{segment}/{index}")).ok())
        .collect();
    Ok(Font { family: family.to_owned(), faces })
}

pub fn file(family: &str, index: usize) -> io::Result<Option<PathBuf>> {
    Ok(installed()?.get(family).and_then(|files| files.iter().nth(index).cloned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_ttf(family: &str) -> Vec<u8> {
        let mut head = vec![0u8; 54];
        head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
        head[18..20].copy_from_slice(&1000u16.to_be_bytes());
        let mut hhea = vec![0u8; 36];
        hhea[34..36].copy_from_slice(&1u16.to_be_bytes());
        let mut maxp = vec![0u8; 6];
        maxp[0..4].copy_from_slice(&0x0000_5000u32.to_be_bytes());
        maxp[4..6].copy_from_slice(&1u16.to_be_bytes());
        let utf16: Vec<u8> = family.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let mut name = Vec::new();
        name.extend_from_slice(&0u16.to_be_bytes());
        name.extend_from_slice(&1u16.to_be_bytes());
        name.extend_from_slice(&18u16.to_be_bytes());
        name.extend_from_slice(&3u16.to_be_bytes());
        name.extend_from_slice(&1u16.to_be_bytes());
        name.extend_from_slice(&0x0409u16.to_be_bytes());
        name.extend_from_slice(&1u16.to_be_bytes());
        name.extend_from_slice(&(utf16.len() as u16).to_be_bytes());
        name.extend_from_slice(&0u16.to_be_bytes());
        name.extend_from_slice(&utf16);
        let tables: [(&[u8; 4], &[u8]); 4] = [(b"head", &head), (b"hhea", &hhea), (b"maxp", &maxp), (b"name", &name)];
        let mut font = Vec::new();
        font.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        font.extend_from_slice(&(tables.len() as u16).to_be_bytes());
        font.extend_from_slice(&64u16.to_be_bytes());
        font.extend_from_slice(&2u16.to_be_bytes());
        font.extend_from_slice(&0u16.to_be_bytes());
        let mut offset = 12 + tables.len() * 16;
        for (tag, data) in tables {
            font.extend_from_slice(tag);
            font.extend_from_slice(&0u32.to_be_bytes());
            font.extend_from_slice(&(offset as u32).to_be_bytes());
            font.extend_from_slice(&(data.len() as u32).to_be_bytes());
            offset += (data.len() + 3) & !3;
        }
        for (_, data) in tables {
            font.extend_from_slice(data);
            while font.len() % 4 != 0 { font.push(0); }
        }
        font
    }

    #[test]
    fn scans_ttf_families_and_skips_hidden_system_fonts() {
        let dir = tempfile::tempdir().unwrap();
        let visible = dir.path().join("Symbols.ttf");
        let hidden = dir.path().join("Hidden.ttf");
        fs::write(&visible, minimal_ttf("Symbols Nerd Font Mono")).unwrap();
        fs::write(&hidden, minimal_ttf(".SF NS Mono")).unwrap();
        let mut families = Families::new();
        scan(dir.path(), &mut families);
        assert_eq!(families.keys().collect::<Vec<_>>(), ["Symbols Nerd Font Mono"]);
        assert_eq!(face(visible, "/fonts/system/test/0".to_owned()).unwrap().stretch, "100%");
    }
}
