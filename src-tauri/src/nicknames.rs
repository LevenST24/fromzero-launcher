//! What people call a program by when the letters are not in its name.

/// (Nicknames, names of the program), all in lowercase and half width. A Chinese
/// nickname is there in pinyin, too. Leave out what `matching` finds anyway: wx
/// for 微信, ai for Adobe Illustrator, gta for Grand Theft Auto V.
const NICKNAMES: &[(&[&str], &[&str])] = &[
    // Work
    (&["ppt"], &["powerpoint", "wps 演示", "wps演示"]),
    (&["ps"], &["photoshop"]),
    (&["lr"], &["lightroom"]),
    (&["dw"], &["dreamweaver"]),
    (&["达芬奇", "dafenqi"], &["davinci resolve"]),
    (&["sw"], &["solidworks"]),
    (&["npp"], &["notepad++"]),
    (&["ahk"], &["autohotkey"]),
    // Web and chat
    (&["谷歌", "谷歌浏览器", "guge"], &["google chrome"]),
    (&["火狐", "火狐浏览器", "huohu"], &["firefox"]),
    // Its program is Weixin.exe since version 4.
    (&["wechat"], &["微信"]),
    (&["企微", "qiwei"], &["企业微信"]),
    (&["tg"], &["telegram"]),
    (&["dc"], &["discord"]),
    (&["b站", "bzhan"], &["哔哩哔哩", "bilibili"]),
    (&["百度云", "baiduyun"], &["百度网盘"]),
    // Windows
    (&["便签", "bianqian"], &["便笺", "sticky notes"]),
    (&["闹钟", "naozhong"], &["时钟"]),
    (&["商店", "应用商店", "shangdian"], &["microsoft store"]),
    // Games
    (&["战网", "zhanwang"], &["battle.net"]),
    (&["育碧", "yubi", "uplay"], &["ubisoft connect"]),
    (&["lol"], &["英雄联盟"]),
    (&["cf"], &["穿越火线"]),
    (&["dnf"], &["地下城与勇士"]),
    (&["csgo"], &["counter-strike 2"]),
    (&["csol"], &["反恐精英online"]),
    (&["ow"], &["overwatch", "守望先锋"]),
    (&["wow"], &["魔兽世界"]),
    (&["gta5"], &["grand theft auto v"]),
    (&["mc"], &["minecraft", "我的世界"]),
    (&["pvz"], &["植物大战僵尸"]),
    (&["吃鸡", "chiji"], &["pubg", "绝地求生"]),
    (&["pubg"], &["绝地求生"]),
    (&["valorant", "瓦罗兰特"], &["无畏契约"]),
    (&["崩铁", "星铁", "bengtie", "xingtie"], &["星穹铁道"]),
    (&["崩3", "崩三"], &["崩坏3"]),
    (&["老头环", "laotouhuan"], &["elden ring", "艾尔登法环"]),
    (&["黑神话", "heishenhua"], &["black myth"]),
    (&["饥荒", "jihuang"], &["don't starve"]),
    (&["星露谷", "xinglugu"], &["stardew valley"]),
];

/// The names of the program that `text` is a nickname of, if it is one.
pub fn meant_by(text: &str) -> &'static [&'static str] {
    let row = NICKNAMES.iter().find(|(typed, _)| typed.contains(&text));
    row.map_or(&[], |(_, names)| names)
}

/// Less than for a name that begins with it or has it as initials, more than
/// for letters somewhere in a word: "ps" is PS助手, then Photoshop, then WPS.
const FITS: u32 = 62;
/// 微信 itself before 企业微信.
const FITS_WHOLE: u32 = 65;

/// How well an app's name fits those of `meant_by`: as whole words, "photoshop"
/// in "adobe photoshop 2025". Chinese has no spaces to go by.
pub fn score(name: &str, meant: &[&str]) -> u32 {
    let same_word = |a: Option<char>, b: Option<char>| {
        a.zip(b).is_some_and(|(a, b)| {
            a.is_ascii_alphanumeric()
                && b.is_ascii_alphanumeric()
                && a.is_ascii_digit() == b.is_ascii_digit()
        })
    };
    let fits = |meant: &&str| {
        name.match_indices(*meant).any(|(at, _)| {
            let (before, after) = (&name[..at], &name[at + meant.len()..]);
            !same_word(before.chars().next_back(), meant.chars().next())
                && !same_word(meant.chars().next_back(), after.chars().next())
        })
    };
    if meant.contains(&name) {
        FITS_WHOLE
    } else if meant.iter().any(fits) {
        FITS
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matching::{AppKeys, Query};
    use std::collections::HashSet;

    fn found(query: &str, name: &str) -> u32 {
        AppKeys::new(name, "").score(&Query::new(query))
    }

    #[test]
    fn every_nickname_is_needed_and_works() {
        let mut seen = HashSet::new();
        for (nicknames, names) in NICKNAMES {
            for nickname in *nicknames {
                assert_eq!(*nickname, nickname.to_lowercase());
                assert!(!nickname.contains(' '), "{nickname}");
                assert!(nickname.chars().nth(1).is_some(), "{nickname}");
                assert!(seen.insert(nickname), "{nickname} is there twice");
                for name in *names {
                    assert_eq!(*name, name.to_lowercase());
                    // Not 72 or the like, for its own letters.
                    assert_eq!(found(nickname, name), FITS_WHOLE, "{nickname} {name}");
                }
            }
        }
    }

    #[test]
    fn programs_as_the_start_menu_calls_them() {
        for (query, name) in [
            ("ppt", "PowerPoint 2016"),
            ("PPT", "Microsoft PowerPoint 2010"),
            ("ｐｐｔ", "WPS 演示"),
            (" ps ", "Adobe Photoshop 2025"),
            ("lr", "Adobe Lightroom Classic"),
            ("sw", "SOLIDWORKS 2024"),
            ("lol", "英雄联盟WeGame版"),
            ("dnf", "地下城与勇士：创新世纪"),
            ("csgo", "Counter-Strike 2"),
            ("gta5", "Grand Theft Auto V Enhanced"),
            ("mc", "Minecraft Launcher"),
            ("星铁", "崩坏：星穹铁道"),
            ("吃鸡", "PUBG: BATTLEGROUNDS"),
            ("黑神话", "Black Myth: Wukong"),
        ] {
            assert!(found(query, name) >= FITS, "{query} {name}");
        }
    }

    #[test]
    fn only_whole_nicknames_and_whole_names() {
        for (query, name) in [
            ("pt", "PowerPoint"),
            ("ppts", "PowerPoint"),
            ("ps", "Photoshopping"),
            ("gta5", "Grand Theft Auto VI"),
            ("csgo", "Counter-Strike 20"),
            ("lo", "英雄联盟"),
        ] {
            assert_eq!(found(query, name), 0, "{query} {name}");
        }
    }

    #[test]
    fn a_name_of_its_own_counts_for_more() {
        let photoshop = found("ps", "Adobe Photoshop 2025");
        for name in ["PS助手", "Paint Studio", "Adobe PS Tools"] {
            assert!(found("ps", name) > photoshop, "{name}");
        }
        assert!(found("lol", "League of Legends") > found("lol", "英雄联盟"));
        assert!(AppKeys::new("相机", "ps").score(&Query::new("ps")) > photoshop);
        // But not letters inside a word, or a guess.
        for name in ["Epson Scan", "WPS Office", "Windows PowerShell"] {
            assert!(found("ps", name) < photoshop, "{name}");
        }
        assert!(found("ow", "Windows Update") < found("ow", "Overwatch"));
        assert!(found("wechat", "微信") > found("wechat", "企业微信"));
    }

    #[test]
    fn a_second_name_can_be_the_one_that_is_meant() {
        let app = AppKeys::new("相册", "").or_name(Some("Adobe Photoshop"));
        assert_eq!(app.score(&Query::new("ps")), FITS);
    }
}
