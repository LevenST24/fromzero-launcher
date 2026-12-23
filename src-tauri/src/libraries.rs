//! The installed games that Steam itself knows. Many have no shortcut, and the
//! folder of one often has another name than the game.

use std::fs;
use std::path::{Path, PathBuf};

const STEAM_GAME: &str = "steam://rungameid/";

pub struct Game {
    pub name: String,
    /// Has the store start the game, like the store's own shortcuts do.
    pub link: String,
    pub folder: PathBuf,
}

/// Whether an app is opened through its store rather than through a file.
pub fn is_link(path: &str) -> bool {
    path.starts_with(STEAM_GAME)
}

pub fn installed() -> Vec<Game> {
    steam_folder().map_or_else(Vec::new, |folder| steam_games(&folder))
}

#[cfg(target_os = "windows")]
fn steam_folder() -> Option<PathBuf> {
    use windows::core::w;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
    let mut path = [0u16; 1024];
    let mut len = std::mem::size_of_val(&path) as u32;
    // SAFETY: Windows is told the buffer's real length, and ends the text with
    // a zero.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Valve\\Steam"),
            w!("SteamPath"),
            RRF_RT_REG_SZ,
            None,
            Some(path.as_mut_ptr().cast()),
            Some(&mut len),
        )
    }
    .ok()
    .ok()?;
    let len = path.iter().position(|&c| c == 0)?;
    // Written as "c:/program files (x86)/steam".
    Some(
        String::from_utf16_lossy(&path[..len])
            .replace('/', "\\")
            .into(),
    )
}

#[cfg(not(target_os = "windows"))]
fn steam_folder() -> Option<PathBuf> {
    None
}

/// The games in Steam's own folder and in its libraries on other drives.
pub fn steam_games(steam: &Path) -> Vec<Game> {
    let mut libraries = vec![steam.to_path_buf()];
    if let Ok(list) = fs::read(steam.join("steamapps").join("libraryfolders.vdf")) {
        let values = vdf_values(&String::from_utf8_lossy(&list));
        let paths = values.into_iter().filter(|(_, key, _)| key == "path");
        libraries.extend(paths.map(|(.., path)| path.into()));
    }
    let mut games: Vec<Game> = Vec::new();
    for library in libraries {
        let library = library.join("steamapps");
        for entry in fs::read_dir(&library).into_iter().flatten().flatten() {
            let file = entry.file_name().to_string_lossy().to_lowercase();
            if !file.starts_with("appmanifest_") || !file.ends_with(".acf") {
                continue;
            }
            let Ok(manifest) = fs::read(entry.path()) else {
                continue;
            };
            let game = steam_game(&String::from_utf8_lossy(&manifest), &library);
            // Steam's own folder is on the list of libraries as well.
            if let Some(game) = game.filter(|new| games.iter().all(|g| g.link != new.link)) {
                games.push(game);
            }
        }
    }
    games
}

/// Reads one appmanifest_*.acf.
fn steam_game(manifest: &str, library: &Path) -> Option<Game> {
    // Installers that games share, such as DirectX.
    const REDISTRIBUTABLES: &str = "228980";
    const INSTALLED: u32 = 4;
    let values = vdf_values(manifest);
    // Deeper ones belong to something else, like the settings for the game.
    let value = |name: &str| {
        let own = values
            .iter()
            .find(|(depth, key, _)| *depth == 1 && key == name);
        own.map(|(.., value)| value.as_str())
            .filter(|v| !v.is_empty())
    };
    let id = value("appid")?;
    // One that is still being downloaded cannot be played.
    let state: u32 = value("stateflags")?.parse().ok()?;
    if id == REDISTRIBUTABLES || state & INSTALLED == 0 {
        return None;
    }
    let folder = library.join("common").join(value("installdir")?);
    let game = Game {
        name: value("name")?.to_string(),
        link: format!("{STEAM_GAME}{id}"),
        folder,
    };
    game.folder.is_dir().then_some(game)
}

/// Every `"key" "value"` of a Valve text file with the number of braces around
/// it. The keys are in lowercase, since Steam has changed their case before.
fn vdf_values(text: &str) -> Vec<(usize, String, String)> {
    let mut values = Vec::new();
    let mut depth = 0usize;
    let mut key = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '{' => {
                depth += 1;
                key = None;
            }
            '}' => depth = depth.saturating_sub(1),
            '"' => {
                let mut string = String::new();
                while let Some(c) = chars.next().filter(|&c| c != '"') {
                    // \\ and \" stand for the second one.
                    string.extend(if c == '\\' { chars.next() } else { Some(c) });
                }
                match key.take() {
                    None => key = Some(string.to_lowercase()),
                    Some(key) => values.push((depth, key, string)),
                }
            }
            _ => {}
        }
    }
    values
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Installs Steam at `top`/Steam with a library at `top`/Library: (library,
    /// id, name, folder, StateFlags). The files are as Steam writes them.
    pub fn install(top: &Path, games: &[(&str, u32, &str, &str, u32)]) {
        let quoted = |path: &Path| path.to_string_lossy().replace('\\', "\\\\");
        let mut list = "\"libraryfolders\"\n{\n".to_string();
        for (i, library) in ["Steam", "Library"].iter().enumerate() {
            let path = top.join(library);
            fs::create_dir_all(path.join("steamapps/common")).unwrap();
            list += &format!(
                "\t\"{i}\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t\t\"label\"\t\t\"\"\n\t\t\"totalsize\"\t\t\"0\"\n\t\t\"apps\"\n\t\t{{\n\t\t\t\"228980\"\t\t\"408413262\"\n\t\t}}\n\t}}\n",
                quoted(&path)
            );
        }
        fs::write(top.join("Steam/steamapps/libraryfolders.vdf"), list + "}\n").unwrap();
        for (library, id, name, folder, state) in games {
            let apps = top.join(library).join("steamapps");
            fs::create_dir_all(apps.join("common").join(folder)).unwrap();
            let launcher = quoted(&top.join("Steam/steam.exe"));
            let manifest = format!(
                "\"AppState\"\n{{\n\t\"appid\"\t\t\"{id}\"\n\t\"Universe\"\t\t\"1\"\n\t\"LauncherPath\"\t\t\"{launcher}\"\n\t\"name\"\t\t\"{name}\"\n\t\"StateFlags\"\t\t\"{state}\"\n\t\"installdir\"\t\t\"{folder}\"\n\t\"LastUpdated\"\t\t\"1672176869\"\n\t\"InstalledDepots\"\n\t{{\n\t\t\"{id}1\"\n\t\t{{\n\t\t\t\"manifest\"\t\t\"5847529232406005\"\n\t\t}}\n\t}}\n\t\"UserConfig\"\n\t{{\n\t\t\"language\"\t\t\"schinese\"\n\t\t\"name\"\t\t\"old\"\n\t}}\n}}\n"
            );
            fs::write(apps.join(format!("appmanifest_{id}.acf")), manifest).unwrap();
        }
    }

    #[test]
    fn steams_games_are_read_from_all_its_libraries() {
        let top = std::env::temp_dir().join(format!("fz-steam-{}", std::process::id()));
        install(
            &top,
            &[
                ("Steam", 620, "Portal 2", "Portal 2", 4),
                ("Library", 2358720, "黑神话：悟空", "BlackMythWukong", 6),
                ("Library", 400, "Say \\\"hi\\\"", "Hi", 4),
                ("Library", 730, "Still downloading", "csgo", 1026),
                (
                    "Steam",
                    228980,
                    "Steamworks Common Redistributables",
                    "Steamworks Shared",
                    4,
                ),
            ],
        );
        fs::write(
            top.join("Library/steamapps/appmanifest_1.acf"),
            "\"AppState\"\n{\n\t\"app",
        )
        .unwrap();
        let mut games = steam_games(&top.join("Steam"));
        games.sort_by(|a, b| a.link.cmp(&b.link));
        let found: Vec<_> = games
            .iter()
            .map(|g| (g.name.as_str(), g.link.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                ("黑神话：悟空", "steam://rungameid/2358720"),
                ("Say \"hi\"", "steam://rungameid/400"),
                ("Portal 2", "steam://rungameid/620"),
            ]
        );
        assert_eq!(
            games[0].folder,
            top.join("Library/steamapps/common/BlackMythWukong")
        );
        // A game whose files are gone.
        fs::remove_dir_all(&games[2].folder).unwrap();
        assert_eq!(steam_games(&top.join("Steam")).len(), 2);
        fs::remove_dir_all(&top).unwrap();
        assert!(steam_games(&top.join("Steam")).is_empty());
    }
}
