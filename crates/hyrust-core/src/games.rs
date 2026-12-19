//! Telling a game by the files it is made of.
//!
//! Adding a game takes a whole folder or archive, so the wrong one (a
//! disk, a system folder, a pile of pictures) has to be told from a game
//! before it is copied. Only the files' names and places are looked at.

/// What a folder's files say it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GameKind {
    RenPy,
    RpgMaker,
    WolfRpg,
    Unity,
    Unreal,
    Godot,
    GameMaker,
    /// Kirikiri, NScripter and other visual novel engines.
    VisualNovel,
    /// Inform, Z-machine, Glulx, TADS and others an interpreter such as
    /// Gargoyle plays.
    InteractiveFiction,
    Flash,
    /// A web page: Twine, HTML games.
    Html,
    /// No engine known, but a program to start.
    Program,
    /// An archive in it, which may be the game: unpacked by hand.
    Packed,
}

impl GameKind {
    pub fn name(self) -> &'static str {
        match self {
            GameKind::RenPy => "Ren'Py",
            GameKind::RpgMaker => "RPG Maker",
            GameKind::WolfRpg => "Wolf RPG",
            GameKind::Unity => "Unity",
            GameKind::Unreal => "Unreal Engine",
            GameKind::Godot => "Godot",
            GameKind::GameMaker => "GameMaker",
            GameKind::VisualNovel => "visual novel",
            GameKind::InteractiveFiction => "interactive fiction",
            GameKind::Flash => "Flash",
            GameKind::Html => "web",
            GameKind::Program => "program",
            GameKind::Packed => "packed",
        }
    }
}

/// The most a game may hold, unpacked. The largest the owner had in 2026
/// was 25 GB, most are under 3.
pub const LARGEST_GAME: u64 = 50 * 1024 * 1024 * 1024;

/// The refusal for files that are no game, saying what would have been.
pub const NOT_A_GAME: &str = "this does not look like a game: no Ren'Py, RPG Maker, Wolf RPG, Unity, Unreal, Godot, GameMaker, visual novel, web, Flash or text adventure files, and no program to start";

/// What one file, by its path in the folder, says the game is.
fn of_file(path: &str) -> Option<GameKind> {
    use GameKind as K;
    let path = path.replace('\\', "/").to_lowercase();
    let name = path.rsplit('/').next().unwrap_or(&path);
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    let within = |dir: &str| path.starts_with(&format!("{dir}/")) || path.contains(&format!("/{dir}/"));
    Some(match ext {
        "rpa" | "rpyc" | "rpy" | "rpymc" => K::RenPy,
        "rgssad" | "rgss2a" | "rgss3a" | "rvdata" | "rvdata2" | "rxdata" | "rpgmvp" | "rpgmvo" | "rpgproject" | "rmmzproject" | "ldb" | "lmt" => K::RpgMaker,
        "wolf" => K::WolfRpg,
        "unity3d" | "assets" => K::Unity,
        "uproject" | "ucas" | "utoc" => K::Unreal,
        "pak" if within("content/paks") => K::Unreal,
        "pck" => K::Godot,
        "xp3" | "nsa" | "ks" | "ypf" => K::VisualNovel,
        "ulx" | "gblorb" | "blorb" | "blb" | "zblorb" | "zlb" | "z3" | "z4" | "z5" | "z6" | "z8" | "t3" | "gam" | "taf" | "hex" | "acd" | "agx" | "asl" | "cas" | "quest" | "aslx" => K::InteractiveFiction,
        "swf" => K::Flash,
        "html" | "htm" => K::Html,
        "zip" | "7z" | "rar" => K::Packed,
        "exe" | "x86_64" | "x86" | "sh" | "jar" | "apk" | "appimage" | "love" | "nw" => match name {
            "rpg_rt.exe" => K::RpgMaker,
            n if n.ends_with("-win64-shipping.exe") || n.ends_with("-win32-shipping.exe") => K::Unreal,
            _ => K::Program,
        },
        _ => match name {
            "unityplayer.dll" | "globalgamemanagers" | "gameassembly.dll" | "data.unity3d" => K::Unity,
            "rpg_core.js" | "rmmz_core.js" | "rpg_managers.js" | "rmmz_managers.js" => K::RpgMaker,
            "basicdata.dat" | "cdatabase.dat" if within("data") => K::WolfRpg,
            "data.win" | "game.unx" | "game.ios" => K::GameMaker,
            "nscript.dat" | "data.xp3" => K::VisualNovel,
            _ if within("contents/macos") => K::Program,
            _ => return None,
        },
    })
}

/// What the files of a folder or an archive, by their paths in it, say it
/// is: the engine most surely told, or none when nothing in it is a game's.
pub fn recognise<'a>(paths: impl IntoIterator<Item = &'a str>) -> Option<GameKind> {
    // the order of the kinds is how sure each is: an engine's own files
    // before a page or a program, which many things have
    paths.into_iter().filter_map(of_file).min()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_are_told_by_their_files() {
        use GameKind as K;
        for (files, kind) in [
            (&["Story-1.0-pc/Story.exe", "Story-1.0-pc/game/script.rpyc", "Story-1.0-pc/renpy/common/00start.rpy"][..], K::RenPy),
            (&["Game.exe", "www/js/rpg_core.js", "www/index.html"], K::RpgMaker),
            (&["Game.exe", "js/rmmz_core.js"], K::RpgMaker),
            (&["Game.exe", "Game.rgss3a"], K::RpgMaker),
            (&["RPG_RT.exe", "Map0001.lmu"], K::RpgMaker),
            (&["Game.exe", "Data.wolf"], K::WolfRpg),
            (&["Game.exe", "Data\\BasicData\\CDataBase.dat"], K::WolfRpg),
            (&["Thing.exe", "UnityPlayer.dll", "Thing_Data/level0"], K::Unity),
            (&["Thing.exe", "Thing/Content/Paks/Thing.pak"], K::Unreal),
            (&["Thing/Binaries/Win64/Thing-Win64-Shipping.exe"], K::Unreal),
            (&["Thing.exe", "Thing.pck"], K::Godot),
            (&["Thing.exe", "data.win"], K::GameMaker),
            (&["cave.gblorb"], K::InteractiveFiction),
            (&["advent.z5"], K::InteractiveFiction),
            (&["My Story.html"], K::Html),
            (&["odd.exe", "readme.txt"], K::Program),
            (&["readme.txt", "game.zip"], K::Packed),
        ] {
            assert_eq!(recognise(files.iter().copied()), Some(kind), "{files:?}");
        }
    }

    #[test]
    fn other_folders_are_no_games() {
        for files in [&["a.png", "b/c.jpg"][..], &["etc/passwd", "proc/self/pagemap"], &["tax.pdf", "letter.docx"], &["film.mkv"], &["hyrust.redb", "files/f00/a.jpg"], &[]] {
            assert_eq!(recognise(files.iter().copied()), None, "{files:?}");
        }
    }
}
