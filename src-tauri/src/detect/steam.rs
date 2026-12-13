//! Steam library discovery (libraryfolders.vdf, appmanifest .acf).

use std::path::{Path, PathBuf};

use crate::types::{Game, GameSource};

/// Steamworks Common Redistributables: installed like a game, but is not one.
const REDISTRIBUTABLES_APP_ID: u32 = 228980;
/// Manifests whose name starts with one of these are tools, not games.
const NON_GAME_NAME_PREFIXES: [&str; 2] = ["Proton", "Steam Linux Runtime"];

/// Library folders listed in `steamapps\libraryfolders.vdf`, in file order, normalised to
/// backslash separators without a trailing one. A malformed file yields no folders.
pub fn parse_library_folders(vdf: &str) -> Vec<PathBuf> {
    let root = parse_vdf(vdf);
    let Some(Vdf::Object(entries)) = root.as_ref().and_then(|root| root.get("libraryfolders"))
    else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|(_, folder)| folder.get_str("path"))
        .filter(|path| !path.trim().is_empty())
        .map(super::normalise_dir)
        .collect()
}

/// The game described by an `appmanifest_<id>.acf` in `<library>\steamapps`.
/// `None` for malformed or truncated files and for apps that are not games.
pub fn parse_app_manifest(acf: &str, library: &Path) -> Option<Game> {
    let root = parse_vdf(acf)?;
    let state = root.get("AppState")?;
    let app_id: u32 = state.get_str("appid")?.trim().parse().ok()?;
    let name = state.get_str("name")?.trim();
    let install_dir = state.get_str("installdir")?.trim();
    if name.is_empty() || install_dir.is_empty() || !is_game(app_id, name) {
        return None;
    }
    Some(Game {
        id: format!("steam:{app_id}"),
        name: name.to_string(),
        install_dir: super::normalise_dir(
            &library.join("steamapps").join("common").join(install_dir).to_string_lossy(),
        ),
        source: GameSource::Steam,
        steam_app_id: Some(app_id),
    })
}

fn is_game(app_id: u32, name: &str) -> bool {
    app_id != REDISTRIBUTABLES_APP_ID
        && !NON_GAME_NAME_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
}

/// Steam's install folder from `HKCU\Software\Valve\Steam\SteamPath`, if Steam is installed.
pub fn steam_root() -> Option<PathBuf> {
    use windows::core::w;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};

    let mut size: u32 = 0;
    // SAFETY: the key and value names are static NUL-terminated wide strings; a null data
    // pointer asks only for the size in bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Valve\Steam"),
            w!("SteamPath"),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if status.is_err() || size == 0 {
        return None;
    }
    let mut buffer = vec![0u16; (size as usize).div_ceil(2)];
    // SAFETY: `buffer` holds `size` bytes, as reported by the call above.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Valve\Steam"),
            w!("SteamPath"),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status.is_err() {
        return None;
    }
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    // Steam stores the path with forward slashes, e.g. `c:/program files (x86)/steam`.
    let path = String::from_utf16_lossy(&buffer[..len]).replace('/', "\\");
    (!path.trim().is_empty()).then(|| PathBuf::from(path.trim()))
}

/// Every game installed in any Steam library known to the Steam install at `root`.
/// Unreadable or malformed files are skipped. `root` is always scanned as a library, even
/// when `libraryfolders.vdf` is missing or malformed; each library and each app id counts once.
pub fn scan(root: &Path) -> Vec<Game> {
    let vdf = std::fs::read_to_string(root.join("steamapps").join("libraryfolders.vdf"))
        .unwrap_or_default();
    let mut libraries = parse_library_folders(&vdf);
    if !libraries.iter().any(|library| same_path(library, root)) {
        libraries.insert(0, root.to_path_buf());
    }

    let mut games: Vec<Game> = Vec::new();
    let mut seen_libraries: Vec<&PathBuf> = Vec::new();
    for library in &libraries {
        if seen_libraries.iter().any(|seen| same_path(seen, library)) {
            continue;
        }
        seen_libraries.push(library);
        for game in scan_library(library) {
            if !games.iter().any(|g| g.id == game.id) {
                games.push(game);
            }
        }
    }
    games
}

fn scan_library(library: &Path) -> Vec<Game> {
    let Ok(entries) = std::fs::read_dir(library.join("steamapps")) else {
        return Vec::new();
    };
    let mut manifests: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| {
            let name =
                path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_ascii_lowercase();
            name.starts_with("appmanifest_") && name.ends_with(".acf")
        })
        .collect();
    manifests.sort();
    manifests
        .iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .filter_map(|acf| parse_app_manifest(&acf, library))
        .collect()
}

/// Windows paths compare case-insensitively and ignore a trailing separator.
fn same_path(a: &Path, b: &Path) -> bool {
    let normalise =
        |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    normalise(a) == normalise(b)
}

/// A value in Valve's KeyValues text format (`.vdf`, `.acf`).
#[derive(Debug, Clone, PartialEq)]
enum Vdf {
    String(String),
    Object(Vec<(String, Vdf)>),
}

impl Vdf {
    /// The first child named `key` (case-insensitive, as Steam treats keys).
    fn get(&self, key: &str) -> Option<&Vdf> {
        match self {
            Vdf::Object(entries) => {
                entries.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v)
            }
            Vdf::String(_) => None,
        }
    }

    fn get_str(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Vdf::String(s) => Some(s),
            Vdf::Object(_) => None,
        }
    }
}

#[derive(Debug, PartialEq)]
enum Token {
    Text(String),
    Open,
    Close,
}

/// Parses a whole KeyValues document into a root object. `None` if the text is malformed:
/// an unterminated string, unbalanced braces or a key with no value.
fn parse_vdf(text: &str) -> Option<Vdf> {
    let tokens = tokenize(text)?;
    let mut tokens = tokens.into_iter();
    let root = parse_object(&mut tokens, false)?;
    Some(Vdf::Object(root))
}

fn parse_object(
    tokens: &mut impl Iterator<Item = Token>,
    nested: bool,
) -> Option<Vec<(String, Vdf)>> {
    let mut entries = Vec::new();
    loop {
        let key = match tokens.next() {
            Some(Token::Text(key)) => key,
            Some(Token::Close) if nested => return Some(entries),
            None if !nested => return Some(entries),
            _ => return None,
        };
        let value = match tokens.next()? {
            Token::Text(value) => Vdf::String(value),
            Token::Open => Vdf::Object(parse_object(tokens, true)?),
            Token::Close => return None,
        };
        entries.push((key, value));
    }
}

fn tokenize(text: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() || c == '\u{feff}' => {}
            '{' => tokens.push(Token::Open),
            '}' => tokens.push(Token::Close),
            '/' if chars.peek() == Some(&'/') => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            '"' => {
                let mut s = String::new();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => match chars.next()? {
                            'n' => s.push('\n'),
                            't' => s.push('\t'),
                            other => s.push(other),
                        },
                        other => s.push(other),
                    }
                }
                tokens.push(Token::Text(s));
            }
            other => {
                // Unquoted token: runs to whitespace, a brace or a quote.
                let mut s = String::from(other);
                while let Some(&next) = chars.peek() {
                    if next.is_whitespace() || matches!(next, '{' | '}' | '"') {
                        break;
                    }
                    s.push(next);
                    chars.next();
                }
                tokens.push(Token::Text(s));
            }
        }
    }
    Some(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::GameSource;

    const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/steam");

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(Path::new(FIXTURES).join(name)).unwrap()
    }

    #[test]
    fn library_folders_lists_every_drive_and_unescapes_backslashes() {
        let libraries = parse_library_folders(&fixture("libraryfolders.vdf"));
        assert_eq!(
            libraries,
            vec![PathBuf::from(r"C:\Program Files (x86)\Steam"), PathBuf::from(r"D:\SteamLibrary")]
        );
    }

    #[test]
    fn forward_slash_and_doubled_backslash_library_paths_are_normalised() {
        let libraries = parse_library_folders(&fixture("libraryfolders_forward_slash.vdf"));
        let raw: Vec<&std::ffi::OsStr> = libraries.iter().map(|p| p.as_os_str()).collect();
        assert_eq!(
            raw,
            vec![r"c:\program files (x86)\steam", r"E:\Games\SteamLibrary", r"F:\Steam\Library"]
        );
    }

    #[test]
    fn game_in_forward_slash_library_has_a_backslash_install_dir() {
        let library = &parse_library_folders(&fixture("libraryfolders_forward_slash.vdf"))[1];
        let game = parse_app_manifest(&fixture("appmanifest_1145360.acf"), library).unwrap();
        assert_eq!(game.install_dir.as_os_str(), r"E:\Games\SteamLibrary\steamapps\common\Hades");
        let game =
            parse_app_manifest(&fixture("appmanifest_1145360.acf"), Path::new("D:/Lib/")).unwrap();
        assert_eq!(game.install_dir.as_os_str(), r"D:\Lib\steamapps\common\Hades");
    }

    #[test]
    fn library_folders_of_garbage_is_empty() {
        assert!(parse_library_folders("not a vdf {{{").is_empty());
        assert!(parse_library_folders("").is_empty());
    }

    #[test]
    fn app_manifest_for_hades() {
        let library = Path::new(r"D:\SteamLibrary");
        let game = parse_app_manifest(&fixture("appmanifest_1145360.acf"), library).unwrap();
        assert_eq!(game.id, "steam:1145360");
        assert_eq!(game.name, "Hades");
        assert_eq!(game.source, GameSource::Steam);
        assert_eq!(game.steam_app_id, Some(1145360));
        assert!(game.install_dir.ends_with(r"steamapps\common\Hades"));
        assert_eq!(game.install_dir, PathBuf::from(r"D:\SteamLibrary\steamapps\common\Hades"));
    }

    #[test]
    fn truncated_app_manifest_is_none() {
        assert_eq!(
            parse_app_manifest(&fixture("appmanifest_truncated.acf"), Path::new(r"C:\")),
            None
        );
    }

    #[test]
    fn redistributables_manifest_is_none() {
        assert_eq!(parse_app_manifest(&fixture("appmanifest_228980.acf"), Path::new(r"C:\")), None);
    }

    #[test]
    fn proton_and_linux_runtime_manifests_are_none() {
        for (id, name) in
            [("1887720", "Proton 7.0"), ("1628350", "Steam Linux Runtime 3.0 (sniper)")]
        {
            let acf = format!(
                "\"AppState\"\n{{\n\t\"appid\"\t\t\"{id}\"\n\t\"name\"\t\t\"{name}\"\n\t\"installdir\"\t\t\"X\"\n}}\n"
            );
            assert_eq!(parse_app_manifest(&acf, Path::new(r"C:\")), None, "{name}");
        }
    }

    #[test]
    fn app_manifest_without_required_fields_is_none() {
        let no_installdir =
            "\"AppState\"\n{\n\t\"appid\"\t\t\"10\"\n\t\"name\"\t\t\"Counter-Strike\"\n}\n";
        assert_eq!(parse_app_manifest(no_installdir, Path::new(r"C:\")), None);
        let bad_appid = "\"AppState\"\n{\n\t\"appid\"\t\t\"ten\"\n\t\"name\"\t\t\"A\"\n\t\"installdir\"\t\t\"A\"\n}\n";
        assert_eq!(parse_app_manifest(bad_appid, Path::new(r"C:\")), None);
    }

    #[test]
    fn scan_skips_garbage_and_falls_back_to_the_root_library() {
        // The fixture root holds an unreadable libraryfolders.vdf, one good manifest and one
        // garbage manifest.
        let root = Path::new(FIXTURES).join("scan");
        let games = scan(&root);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].id, "steam:1145360");
        assert_eq!(games[0].install_dir, root.join(r"steamapps\common\Hades"));
    }

    #[test]
    fn scan_reads_every_library_listed() {
        let root = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let escape = |p: &Path| p.display().to_string().replace('\\', "\\\\");
        let vdf = format!(
            "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}\n",
            escape(root.path()),
            escape(second.path())
        );
        let root_apps = root.path().join("steamapps");
        let second_apps = second.path().join("steamapps");
        std::fs::create_dir_all(&root_apps).unwrap();
        std::fs::create_dir_all(&second_apps).unwrap();
        std::fs::write(root_apps.join("libraryfolders.vdf"), vdf).unwrap();
        std::fs::write(root_apps.join("appmanifest_228980.acf"), fixture("appmanifest_228980.acf"))
            .unwrap();
        std::fs::write(
            second_apps.join("appmanifest_1145360.acf"),
            fixture("appmanifest_1145360.acf"),
        )
        .unwrap();
        std::fs::write(second_apps.join("appmanifest_1.acf"), fixture("appmanifest_truncated.acf"))
            .unwrap();

        let games = scan(root.path());
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].install_dir, second.path().join(r"steamapps\common\Hades"));
    }

    #[test]
    fn steam_root_when_present_is_an_absolute_backslash_path() {
        // Depends on the machine: only checks the shape of the answer when Steam is installed.
        if let Some(root) = steam_root() {
            assert!(root.is_absolute(), "{}", root.display());
            assert!(!root.to_string_lossy().contains('/'), "{}", root.display());
        }
    }

    #[test]
    fn scan_of_missing_root_is_empty() {
        assert!(scan(Path::new(r"Z:\definitely\not\here")).is_empty());
    }
}
