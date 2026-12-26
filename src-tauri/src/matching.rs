//! How well a typed query fits an app's name.

use crate::nicknames;
use pinyin::{Pinyin, ToPinyin, ToPinyinMulti};

/// The letters, digits and signs that input methods also type in full width,
/// ｗｘ（１） for wx(1), as the ordinary ones.
fn half_width(text: &str) -> String {
    let half = |c| match c {
        '\u{3000}' => ' ',
        '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
        _ => c,
    };
    text.chars().map(half).collect()
}

/// What the user typed: as text, and split into words of letters and digits.
pub struct Query {
    text: String,
    words: Vec<Vec<char>>,
    /// If it is a nickname: what the program that is meant is called.
    meant: &'static [&'static str],
}

impl Query {
    pub fn new(query: &str) -> Self {
        let text = half_width(query).trim().to_lowercase();
        let words = text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(|word| word.chars().collect())
            .collect();
        let meant = nicknames::meant_by(&text);
        Self { text, words, meant }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
}

/// A part of a name that can be typed by its first letters: an English word,
/// a number, or one Chinese character.
struct Unit {
    /// Lowercase spellings. Of a Chinese character: itself, its usual pinyin,
    /// then its other readings (乐: le, yue).
    spellings: Vec<Vec<char>>,
}

const USUAL_SPELLINGS: usize = 2;

impl Unit {
    fn word(chars: &[char]) -> Self {
        let lower = chars.iter().flat_map(|c| c.to_lowercase()).collect();
        Self {
            spellings: vec![lower],
        }
    }

    fn character(c: char) -> Self {
        let mut spellings = vec![vec![c]];
        let usual = c.to_pinyin();
        let others = c.to_pinyin_multi().into_iter().flatten();
        for reading in usual.into_iter().chain(others) {
            let reading = typed_pinyin(reading);
            // Input methods take both lve and lue for 略.
            for typed in [reading.replace("ve", "ue"), reading] {
                let typed = typed.chars().collect();
                if !spellings.contains(&typed) {
                    spellings.push(typed);
                }
            }
        }
        Self { spellings }
    }
}

/// Pinyin as it is typed: 旅 is lü, and v is the key for ü.
fn typed_pinyin(reading: Pinyin) -> String {
    reading.plain().replace('ü', "v")
}

/// Splits "Visual Studio Code", "GitHub", "7-Zip" and "QQ音乐" where a reader
/// would.
fn units(name: &str) -> Vec<Unit> {
    let chars: Vec<char> = name.chars().collect();
    let mut units = Vec::new();
    let mut start = 0;
    for i in 0..chars.len() {
        let c = chars[i];
        if !c.is_alphanumeric() {
            start = i + 1;
            continue;
        }
        if !c.is_ascii() && (c.to_pinyin().is_some() || !c.is_lowercase() && !c.is_uppercase()) {
            units.push(Unit::character(c));
            start = i + 1;
            continue;
        }
        let ends = chars.get(i + 1).map_or(true, |&next| {
            !next.is_alphanumeric()
                || next.is_ascii() != c.is_ascii()
                || next.is_ascii_digit() != c.is_ascii_digit()
                || next.is_uppercase()
                    && (!c.is_uppercase()
                        // The P of "VLCPlayer" starts a word.
                        || chars.get(i + 2).is_some_and(|after| after.is_lowercase()))
        });
        if ends {
            units.push(Unit::word(&chars[start..=i]));
            start = i + 1;
        }
    }
    units
}

/// Where a word starts in a program's name: "WindowsCalculator", "QQMusic",
/// "cpu-z".
fn word_starts(program: &str) -> impl Iterator<Item = usize> + '_ {
    let mut before = ' ';
    program.char_indices().filter_map(move |(at, c)| {
        let next = program[at + c.len_utf8()..].chars().next();
        let start = c.is_alphanumeric()
            && (!before.is_alphanumeric()
                || c.is_uppercase()
                    && (before.is_lowercase() || next.is_some_and(char::is_lowercase)));
        before = c;
        start.then_some(at)
    })
}

/// The units that `word` uses up when typed from unit `from` on, taking at
/// least one letter of each: "vsc", "vscode" and "viscode" all fit Visual
/// Studio Code. Returns the first unit left over.
fn typed_from(word: &[char], units: &[Unit], from: usize, readings: usize) -> Option<usize> {
    // Which numbers of letters can be used up so far.
    let mut used = vec![false; word.len() + 1];
    used[0] = true;
    for (i, unit) in units.iter().enumerate().skip(from) {
        let mut next = vec![false; word.len() + 1];
        for start in (0..word.len()).filter(|&n| used[n]) {
            for spelling in unit.spellings.iter().take(readings) {
                let same = word[start..]
                    .iter()
                    .zip(spelling)
                    .take_while(|(a, b)| a == b)
                    .count();
                next[start + 1..=start + same].fill(true);
            }
        }
        if next[word.len()] {
            return Some(i + 1);
        }
        if !next.contains(&true) {
            return None;
        }
        used = next;
    }
    None
}

/// The search keys of one app, made once per app list.
pub struct AppKeys {
    /// Lowercase.
    pub name: String,
    /// The usual pinyin of the whole name.
    pinyin: String,
    units: Vec<Unit>,
    /// What the program itself is called, in lowercase, from each of its words
    /// on: "windowscalculator" and "calculator".
    program: Vec<String>,
    /// Another name of the app that is not shown.
    other: Option<Box<AppKeys>>,
}

impl AppKeys {
    pub fn new(name: &str, program: &str) -> Self {
        let name = &half_width(name);
        let mut pinyin = String::new();
        for c in name.chars() {
            match c.to_pinyin() {
                Some(reading) => pinyin.push_str(&typed_pinyin(reading)),
                None => pinyin.extend(c.to_lowercase()),
            }
        }
        Self {
            name: name.to_lowercase(),
            pinyin,
            units: units(name),
            program: word_starts(program)
                .map(|at| program[at..].to_lowercase())
                .collect(),
            other: None,
        }
    }

    /// 0 if the query does not fit; otherwise more for a closer fit: the exact
    /// name, its start, the exact program, initials from the first word on, a
    /// later word, a nickname, letters inside a word. How often an app is used
    /// (`usage::MAX_BONUS`) can move it past the next ones, but nothing passes
    /// the exact name.
    pub fn score(&self, query: &Query) -> u32 {
        let other = self.other.as_ref().map_or(0, |keys| keys.name_score(query));
        self.name_score(query)
            .max(self.program_score(&query.text))
            .max(other)
            .max(self.nickname_score(query))
    }

    fn nickname_score(&self, query: &Query) -> u32 {
        let other = self.other.as_ref();
        let other = other.map_or(0, |keys| keys.nickname_score(query));
        nicknames::score(&self.name, query.meant).max(other)
    }

    /// "cmd" and "calc" on a Chinese Windows, where the names are 命令提示符
    /// and 计算器. One letter would find too much.
    fn program_score(&self, text: &str) -> u32 {
        match self.program.iter().position(|p| p.starts_with(text)) {
            Some(0) if self.program[0] == text => 75,
            Some(_) if text.chars().nth(1).is_some() => 30,
            _ => 0,
        }
    }

    /// Whether one letter was typed, and it is the first of the name's usual
    /// pinyin: w fits 微信 as well as Word.
    fn starts_with_letter(&self, text: &str) -> bool {
        let mut typed = text.chars();
        let (Some(letter), None) = (typed.next(), typed.next()) else {
            return false;
        };
        self.units.first().is_some_and(|unit| {
            let mut usual = unit.spellings.iter().take(USUAL_SPELLINGS);
            usual.any(|spelling| spelling[0] == letter)
        })
    }

    /// Whether the query goes on to the end of the name, but for a version: "yx"
    /// is all of 运行 and only half of 印象笔记. Decides between equal scores.
    pub fn is_typed_out(&self, query: &Query) -> bool {
        let version = |unit: &Unit| unit.spellings[0].iter().all(char::is_ascii_digit);
        typed_span(&self.units, &query.words, usize::MAX).is_some_and(|(start, end)| {
            // The start of a single word says nothing: "obs" is not Obsidian.
            end - start > 1 && self.units[end..].iter().all(version)
        })
    }

    fn name_score(&self, query: &Query) -> u32 {
        let text = query.text.as_str();
        if self.name == text {
            return 100;
        }
        if self.name.starts_with(text) || self.starts_with_letter(text) {
            return 80;
        }
        let mut contained = self.name.match_indices(text).peekable();
        if contained.peek().is_some() {
            let word_start = contained.any(|(at, _)| {
                self.name[..at]
                    .chars()
                    .next_back()
                    .map_or(true, |before| !before.is_ascii_alphanumeric())
            });
            return if word_start { 70 } else { 60 };
        }
        // The usual readings first: a rare one is a weaker sign.
        for (readings, penalty) in [(USUAL_SPELLINGS, 0), (usize::MAX, 3)] {
            if let Some(first) = typed(&self.units, &query.words, readings) {
                return if first == 0 { 72 } else { 40 } - penalty;
            }
        }
        if self.pinyin.contains(text) {
            return 20;
        }
        0
    }

    /// Lets the app be found by a second name as well as by its own.
    pub fn or_name(mut self, name: Option<&str>) -> Self {
        self.other = name.map(|name| Box::new(Self::new(name, "")));
        self
    }
}

/// Whether `word` could be typed somewhere in a file's name, which is in
/// lowercase. A yes still has to be checked, a no is final: `units` and `typed`
/// take over ten times as long, and a full drive has very many Chinese names.
fn may_be_typed(word: &[char], name: &str) -> bool {
    // Bit n stands for "the first n letters are used up".
    let word = &word[..word.len().min(63)];
    if !word.iter().all(|c| c.is_ascii() || c.to_pinyin().is_some()) {
        return true; // Kana and the like: too rare to be worth it.
    }
    let whole = 1u64 << word.len();
    let next = |used: u64, letters: &[char]| {
        let fits = word.iter().enumerate();
        let fits = fits.filter(|&(n, c)| used >> n & 1 != 0 && letters.contains(c));
        fits.fold(0, |next, (n, _)| next | 2 << n)
    };
    // After the unit before; within this one, after all its letters so far; and
    // after any number of them.
    let (mut before, mut within, mut any) = (0, 0, 0);
    let mut last = ' ';
    for c in name.chars() {
        let same_word = c.is_ascii_alphanumeric()
            && last.is_ascii_alphanumeric()
            && c.is_ascii_digit() == last.is_ascii_digit();
        if !same_word {
            if last.is_ascii_alphanumeric() || last.to_pinyin().is_some() {
                before = any;
            }
            // Every unit can be the first one.
            (within, any) = (before | 1, 0);
        }
        last = c;
        if c.is_ascii() {
            within = next(within, &[c]);
            any |= within;
        } else {
            any |= next(within, &[c]);
        }
        for reading in c.to_pinyin_multi().into_iter().flatten() {
            let mut used = within;
            for letter in reading.plain().chars() {
                used = match letter {
                    'ü' => next(used, &['v', 'u']),
                    _ => next(used, &[letter]),
                };
                any |= used;
            }
        }
        if any & whole != 0 {
            return true;
        }
    }
    false
}

/// The unit at which the first query word starts, if every word can be
/// typed in order. Only a space in the query may skip units ("visual code").
fn typed(units: &[Unit], words: &[Vec<char>], readings: usize) -> Option<usize> {
    typed_span(units, words, readings).map(|(start, _)| start)
}

/// The same, with the first unit left over after the last word.
fn typed_span(units: &[Unit], words: &[Vec<char>], readings: usize) -> Option<(usize, usize)> {
    let (first, rest) = words.split_first()?;
    (0..units.len()).find_map(|start| {
        let mut end = typed_from(first, units, start, readings)?;
        for word in rest {
            end = (end..units.len()).find_map(|i| typed_from(word, units, i, readings))?;
        }
        Some((start, end))
    })
}

/// Whether `name` has `text` from the start of a word on, leaving out what is
/// neither letter nor digit: 报告2025 in "年终报告_2025".
fn contains_joined(name: &str, text: &str) -> bool {
    let first = text.chars().next();
    let mut before = ' ';
    name.char_indices().any(|(at, c)| {
        let inside = c.is_ascii_alphanumeric()
            && before.is_ascii_alphanumeric()
            && c.is_ascii_digit() == before.is_ascii_digit();
        before = c;
        Some(c) == first && !inside && {
            let mut rest = name[at..].chars().filter(|c| c.is_alphanumeric());
            text.chars().all(|typed| rest.next() == Some(typed))
        }
    })
}

/// Puts spaces around a year or date, as in 总结2025. Shorter numbers belong to
/// what they were typed with, as in 第2章.
fn part_years(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut parted = String::new();
    for run in chars.chunk_by(|a, b| a.is_ascii_digit() == b.is_ascii_digit()) {
        let space = if run[0].is_ascii_digit() && run.len() >= 4 {
            " "
        } else {
            ""
        };
        parted.extend([space, &String::from_iter(run), space]);
    }
    parted
}

/// For a single word like "baogao", match directly against the spellings.
/// This is the same prefix search as typed_from, but without building Units,
/// strings and a new vector for each character in hundreds of thousands of names.
struct LatinWord {
    positions: [u64; 26],
    end: u64,
}

impl LatinWord {
    fn new(text: &str) -> Option<Self> {
        if !(2..64).contains(&text.len()) || !text.bytes().all(|c| c.is_ascii_lowercase()) {
            return None;
        }
        let mut positions = [0; 26];
        for (i, c) in text.bytes().enumerate() {
            positions[(c - b'a') as usize] |= 1 << i;
        }
        Some(Self {
            positions,
            end: 1 << text.len(),
        })
    }

    // Bit n means n letters have matched. Any nonempty prefix of a spelling
    // can be used, so both "bg" and "baog" fit 报告.
    fn advance(&self, mut matched: u64, spelling: &str) -> u64 {
        let mut next = 0;
        for c in spelling.bytes() {
            if !c.is_ascii_lowercase() {
                break;
            }
            matched = (matched & self.positions[(c - b'a') as usize]) << 1;
            if matched == 0 {
                break;
            }
            next |= matched;
        }
        next
    }

    // Word boundaries involving accented letters and other scripts are
    // handled by the general tokenizer, including inside mixed names.
    fn supports(name: &str) -> bool {
        name.chars()
            .all(|c| c.is_ascii() || !c.is_alphanumeric() || c.to_pinyin().is_some())
    }

    fn rank(&self, mut name: &str) -> Option<u8> {
        // Keep matches from the beginning separate, for their better rank.
        let (mut prefix, mut anywhere) = (1, 0);
        let mut found = false;
        while let Some(c) = name.chars().next() {
            let (mut head, mut any) = (0, 0);
            let mut accept = |spelling: &str| {
                if prefix != 0 {
                    head |= self.advance(prefix, spelling);
                }
                any |= self.advance(anywhere | 1, spelling);
            };
            if c.is_ascii_lowercase() {
                let len = name.bytes().take_while(u8::is_ascii_lowercase).count();
                accept(&name[..len]);
                name = &name[len..];
            } else {
                name = &name[c.len_utf8()..];
                if !c.is_alphanumeric() {
                    continue;
                }
                for reading in c.to_pinyin_multi().into_iter().flatten() {
                    let plain = reading.plain();
                    if plain.is_ascii() {
                        accept(plain);
                    } else {
                        let typed = typed_pinyin(reading);
                        accept(&typed);
                        accept(&typed.replace("ve", "ue"));
                    }
                }
            }
            if head & self.end != 0 {
                return Some(5);
            }
            found |= any & self.end != 0;
            if found && head == 0 {
                return Some(6);
            }
            (prefix, anywhere) = (head, any);
        }
        found.then_some(6)
    }
}

/// What the user typed to find a file.
pub struct FileQuery {
    text: String,
    words: Vec<String>,
    /// The words, with years and dates as words of their own.
    parts: Vec<String>,
    /// Whether it can be a name without its spaces and signs.
    joined: bool,
    /// To match the pinyin of Chinese names, if some of it can be pinyin.
    letters: Option<Query>,
    latin_word: Option<LatinWord>,
}

impl FileQuery {
    pub fn new(query: &str) -> Self {
        let text = half_width(query).trim().to_lowercase();
        let latin = text.chars().filter(char::is_ascii_alphabetic).count();
        let chinese = text.chars().any(|c| c.to_pinyin().is_some());
        let split = |text: &str| text.split_whitespace().map(str::to_string).collect();
        let parted = part_years(&text);
        Self {
            words: split(&text),
            parts: split(&parted),
            // Two letters would fit too much.
            joined: text.chars().count() > 2 && text.chars().all(char::is_alphanumeric),
            letters: (latin >= 2 || latin == 1 && chinese).then(|| Query::new(&parted)),
            latin_word: LatinWord::new(&text),
            text,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Lower is better: the exact name, names that start with the query, that
    /// have a word that does, that contain it, that contain all its words or
    /// contain it but for spaces and signs, and those whose pinyin and type fit
    /// its words.
    pub fn rank(&self, name: &str, is_dir: bool) -> Option<u8> {
        // Most names are ASCII, and there can be very many.
        let lower = if name.is_ascii() {
            name.to_ascii_lowercase()
        } else {
            half_width(name).to_lowercase()
        };
        let text = self.text.as_str();
        let (stem, extension) = match lower.rfind('.') {
            Some(dot) if dot > 0 && !is_dir => (&lower[..dot], &lower[dot + 1..]),
            _ => (lower.as_str(), ""),
        };
        if lower == text || stem == text {
            return Some(0);
        }
        if lower.starts_with(text) {
            return Some(1);
        }
        let mut contained = lower.match_indices(text).peekable();
        if contained.peek().is_some() {
            let word_start = contained.any(|(at, _)| {
                let before = lower[..at].chars().next_back();
                before.is_some_and(|c| !c.is_ascii_alphanumeric())
            });
            return Some(if word_start { 2 } else { 3 });
        }
        if self.words.len() > 1 && self.words.iter().all(|word| lower.contains(word)) {
            return Some(4);
        }
        if self.joined && contains_joined(stem, text) {
            return Some(4);
        }
        if self.parts.len() > self.words.len()
            && self.parts.iter().all(|part| contains_joined(stem, part))
        {
            return Some(4);
        }
        let letters = self.letters.as_ref()?;
        if !stem.chars().any(|c| c.to_pinyin().is_some()) {
            return None;
        }
        if let Some(word) = self
            .latin_word
            .as_ref()
            .filter(|_| LatinWord::supports(stem))
        {
            return word.rank(stem);
        }
        let is_type = |word: &[char]| extension.starts_with(&String::from_iter(word));
        if !(letters.words.iter()).all(|word| may_be_typed(word, stem) || is_type(word)) {
            return None;
        }
        let units = units(stem);
        let mut first = usize::MAX;
        for word in &letters.words {
            let from = |&at: &usize| typed_from(word, &units, at, usize::MAX).is_some();
            match (0..units.len()).find(from) {
                Some(at) => first = first.min(at),
                None if is_type(word) => {}
                None => return None,
            }
        }
        match first {
            0 => Some(5),
            // Only its type was typed.
            usize::MAX => None,
            _ => Some(6),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn score(query: &str, name: &str) -> u32 {
        AppKeys::new(name, "").score(&Query::new(query))
    }

    #[test]
    fn names_match_exactly_then_from_the_start_then_inside() {
        assert_eq!(score(" Chrome ", "Chrome"), 100);
        assert_eq!(score("ch", "Chrome"), 80);
        assert_eq!(score("chrome", "Google Chrome"), 70);
        assert_eq!(score("rom", "Chrome"), 60);
        assert_eq!(score("助手", "微信助手"), 70);
        assert_eq!(score("notepad++", "Notepad++"), 100);
        assert_eq!(score("xyz", "微信"), 0);
    }

    #[test]
    fn a_name_is_only_ruled_out_if_it_cannot_be_typed() {
        // Numbers that look random, the same each time.
        let mut seed = 1u64;
        let mut below = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 33) as usize % n
        };
        let parts: Vec<char> = "微旅略女乐重行银〇虐é한жー２０09abuvwx-_. ("
            .chars()
            .collect();
        let mut fitting = 0;
        for _ in 0..40_000 {
            let name: String = (0..1 + below(7))
                .map(|_| match below(5) {
                    0 => char::from_u32(0x4e00 + below(0x5000) as u32).unwrap(),
                    _ => parts[below(parts.len())],
                })
                .collect();
            // Typed from the spellings of some neighbours.
            let units = units(&name);
            let from = below(units.len().max(1));
            let mut word = Vec::new();
            for unit in units.iter().skip(from).take(1 + below(3)) {
                let spelling = &unit.spellings[below(unit.spellings.len())];
                word.extend(&spelling[..1 + below(spelling.len())]);
            }
            // Half in Chinese, sometimes.
            if let Some(c) = word.first_mut().filter(|_| below(4) == 0) {
                *c = units[from].spellings[0][0];
            }
            if below(8) == 0 {
                word.push('u');
            }
            // The optimized file matcher must also preserve which matches
            // begin at the first unit, including polyphonic characters.
            if word.len() >= 2 && word.iter().all(char::is_ascii_lowercase) {
                let text = word.iter().collect::<String>();
                let mut query = FileQuery::new(&text);
                let optimized = query.rank(&name, false);
                query.latin_word = None;
                assert_eq!(optimized, query.rank(&name, false), "{word:?} {name}");
            }
            if !word.is_empty() && typed(&units, &[word.clone()], usize::MAX).is_some() {
                fitting += 1;
                assert!(may_be_typed(&word, &name), "{word:?} {name}");
            }
        }
        assert!(fitting > 10_000, "{fitting}");
        let word: Vec<char> = "bg".chars().collect();
        assert!(!may_be_typed(&word, "实验报表.docx"));
        // Longer than any name.
        assert!(!may_be_typed(&['a'; 200], "啊"));
        assert!(may_be_typed(&['a'; 200], &"啊".repeat(200)));
    }

    #[test]
    fn pinyin_by_initials_syllables_or_both() {
        for query in ["wx", "wei", "weix", "weixin", "wxin", "wei xin"] {
            assert_eq!(score(query, "微信"), 72, "{query}");
        }
        assert_eq!(score("xin", "微信"), 40);
        assert_eq!(score("ixin", "微信"), 20);
        assert_eq!(score("网易 音乐", "网易云音乐"), 72);
    }

    #[test]
    fn one_letter_fits_the_first_character_as_well_as_the_first_letter() {
        assert_eq!(score("w", "微信"), 80);
        assert_eq!(score("w", "WPS Office"), 80);
        assert_eq!(score("x", "微信"), 40);
        // 重 is mostly zhong.
        assert!(score("z", "重庆出行") > score("c", "重庆出行"));
        assert!(score("c++", "词典") < 80);
    }

    #[test]
    fn a_name_typed_out_to_its_end() {
        let out = |query: &str, name: &str| AppKeys::new(name, "").is_typed_out(&Query::new(query));
        for (query, name) in [
            ("yx", "运行"),
            ("wei xin", "微信"),
            ("yinhang", "厦门银行"),
            ("as", "Android Studio"),
            ("ws", "WebStorm 2024.3"),
        ] {
            assert!(out(query, name), "{query} {name}");
        }
        for (query, name) in [
            ("yx", "印象笔记"),
            ("as", "AMD Software: Adrenalin Edition"),
            ("obs", "Obsidian"),
            ("yx", "微信"),
            ("", "微信"),
        ] {
            assert!(!out(query, name), "{query} {name}");
        }
    }

    #[test]
    fn characters_with_several_readings() {
        for (query, name) in [
            ("yinyue", "QQ音乐"),
            ("qqyy", "QQ音乐"),
            ("wyyyy", "网易云音乐"),
            ("yinhang", "中国银行"),
            ("zgyh", "中国银行"),
            ("chongqing", "重庆出行"),
        ] {
            assert!(score(query, name) >= 37, "{query} {name}");
        }
        // ü is typed as v.
        assert_eq!(score("lvxing", "旅行"), 72);
        assert_eq!(score("zhanlue", "战略版"), 72);
        assert_eq!(score("zhanlve", "战略版"), 69);
        assert_eq!(score("ongnv", "公主与龙女"), 20);
        // The usual reading still works, and wins.
        assert!(score("yinle", "QQ音乐") > score("yinyue", "QQ音乐"));
    }

    #[test]
    fn single_word_file_search_agrees_with_the_general_matcher() {
        let names = [
            "年度报告_2025.docx",
            "报告.xlsx",
            "ABC报告",
            "旅行为略",
            "战略版",
            "女儿",
            "音乐",
            "我爱重庆",
            "中-国银行",
            "QQ音乐",
            "报告２号",
            "a乐b",
            "计划-第2章",
            "打ち合わせ_旅行",
            "微略女孩",
            "实验报表.docx",
        ];
        for text in [
            "baogao",
            "bg",
            "bga",
            "bgao",
            "baog",
            "abcbaogao",
            "qyy",
            "qqyy",
            "lv",
            "lu",
            "lue",
            "lve",
            "zhanlue",
            "nv",
            "yinyue",
            "chongq",
            "xing",
            "yh",
            "yinhan",
            "ayb",
            "报告bg",
            "ｂａｏｇａｏ",
            "jianli pdf",
        ] {
            let fast = FileQuery::new(text);
            let mut general = FileQuery::new(text);
            general.latin_word = None;
            for name in names {
                assert_eq!(
                    fast.rank(name, false),
                    general.rank(name, false),
                    "{text} {name}"
                );
            }
        }
        assert!(LatinWord::new(&"a".repeat(64)).is_none());
        let word = LatinWord::new(&"a".repeat(63)).unwrap();
        assert_eq!(word.rank(&"啊".repeat(63)), Some(5));
    }

    #[test]
    fn file_names_by_words_in_any_order_and_by_pinyin() {
        let rank = |query: &str, name: &str| FileQuery::new(query).rank(name, false);
        assert_eq!(rank("Report", "report.docx"), Some(0));
        assert_eq!(rank("报告", "报告 2025.docx"), Some(1));
        assert_eq!(rank("2025", "报告 2025.docx"), Some(2));
        assert_eq!(rank("ort", "report.docx"), Some(3));
        assert_eq!(rank("2025 报告", "年终报告_2025.docx"), Some(4));
        assert_eq!(rank("2024 报告", "年终报告_2025.docx"), None);
        for query in ["baogao", "bg", "baog"] {
            assert_eq!(rank(query, "报告.docx"), Some(5), "{query}");
            assert_eq!(rank(query, "年终报告.docx"), Some(6), "{query}");
        }
        assert_eq!(rank("yinyue", "我的音乐.txt"), Some(6));
        assert_eq!(rank("lvxing", "旅行 2025"), Some(5));
        // One letter fits too much, and English names have no initials here.
        assert_eq!(rank("b", "报告.docx"), None);
        assert_eq!(rank("mr", "my report.txt"), None);
        assert_eq!(rank("docx", "报告.docx"), Some(2));
    }

    #[test]
    fn file_names_typed_without_their_spaces_and_signs() {
        let rank = |query: &str, name: &str| FileQuery::new(query).rank(name, false);
        for (query, name) in [
            ("报告2025", "报告_2025.docx"),
            ("报告2025", "年终报告（2025）.docx"),
            ("2025年报告", "2025年 报告.docx"),
            ("实验报告3", "大学物理实验报告 - 3.pdf"),
            ("20251223", "扫描 2025-12-23.pdf"),
            ("report2025", "Annual Report 2025.docx"),
        ] {
            assert_eq!(rank(query, name), Some(4), "{query} {name}");
        }
        // Not from inside a word, not two letters, and signs that were typed count.
        assert_eq!(rank("art", "my car test.txt"), None);
        assert_eq!(rank("as", "a sample.txt"), None);
        assert_eq!(rank("v1.2", "v12 notes.txt"), None);
        assert_eq!(rank("报告2024", "报告_2025.docx"), None);
        assert_eq!(rank("第3章", "第13章.docx"), None);
        assert_eq!(rank("报告2025", "报告2025.docx"), Some(0));
    }

    #[test]
    fn file_names_by_year_and_subject_in_any_order() {
        let rank = |query: &str, name: &str| FileQuery::new(query).rank(name, false);
        for (query, name) in [
            ("2025总结", "2025年终总结.docx"),
            ("总结2025", "2025年终总结.docx"),
            ("旅行2025", "旅行照片 2025.zip"),
            ("会议纪要1220", "会议纪要2025-12-20.docx"),
        ] {
            assert_eq!(rank(query, name), Some(4), "{query} {name}");
        }
        assert_eq!(rank("2024总结", "2025年终总结.docx"), None);
        assert_eq!(rank("2025总结", "12025 总结.docx"), None);
        assert_eq!(rank("第2章", "2班 第1章.docx"), None);
        // In pinyin, too.
        assert_eq!(rank("zongjie2025", "2025年终总结.docx"), Some(5));
        assert_eq!(rank("zongjie 2025", "年终总结_2025.docx"), Some(6));
        assert_eq!(rank("zongjie2024", "2025年终总结.docx"), None);
    }

    #[test]
    fn file_names_by_pinyin_and_type_or_half_in_chinese() {
        let rank = |query: &str, name: &str| FileQuery::new(query).rank(name, false);
        for query in ["jianli pdf", "jl p", "jianli.pdf", "pdf jianli"] {
            assert_eq!(rank(query, "简历.pdf"), Some(5), "{query}");
            assert_eq!(rank(query, "个人简历.pdf"), Some(6), "{query}");
            assert_eq!(rank(query, "简历.docx"), None, "{query}");
        }
        assert_eq!(rank("个人jl", "个人简历.pdf"), Some(5));
        assert_eq!(rank("租房h", "租房合同.pdf"), Some(5));
        assert_eq!(rank("租房jl", "租房合同.pdf"), None);
        assert_eq!(rank("pdf.", "简历.pdf"), None);
    }

    #[test]
    fn full_width_letters_are_ordinary_ones() {
        assert_eq!(score("ｗｘ", "微信"), score("wx", "微信"));
        assert_eq!(score("ＱＱ", "QQ"), 100);
        assert_eq!(score("ps", "ＰＳ助手"), 80);
        assert_eq!(score("崩坏：星", "崩坏:星穹铁道"), 80);
        let rank = |query: &str, name: &str| FileQuery::new(query).rank(name, false);
        assert_eq!(rank("报告（１）", "报告(1).docx"), Some(0));
        assert_eq!(rank("报告(1)", "报告（1）.docx"), Some(0));
        assert_eq!(rank("ｂａｏｇａｏ", "报告.docx"), Some(5));
    }

    #[test]
    fn english_initials_and_word_parts() {
        for query in [
            "vsc",
            "vs code",
            "vscode",
            "vis stu",
            "visual code",
            "v s c",
        ] {
            assert_eq!(score(query, "Visual Studio Code"), 72, "{query}");
        }
        assert_eq!(score("gh", "GitHub Desktop"), 72);
        assert_eq!(score("7z", "7-Zip File Manager"), 72);
        assert_eq!(score("vp", "VLCPlayer"), 72);
        // Nicknames, not letters of the name.
        assert_eq!(score("ppt", "PowerPoint"), 65);
        assert_eq!(score("ps", "Adobe Photoshop"), 62);
        // Words keep their order, and letters inside a word are no initials.
        assert_eq!(score("code vs", "Visual Studio Code"), 0);
        assert_eq!(score("sud", "Visual Studio Code"), 0);
    }

    #[test]
    fn programs_are_found_by_their_own_name() {
        let score = |query: &str, name: &str, program: &str| {
            AppKeys::new(name, program).score(&Query::new(query))
        };
        assert_eq!(score("CMD", "命令提示符", "cmd"), 75);
        assert_eq!(score("calc", "计算器", "WindowsCalculator"), 30);
        assert_eq!(score("notepad", "记事本", "WindowsNotepad"), 30);
        assert_eq!(score("wechat", "微信", "WeChat"), 75);
        assert_eq!(score("music", "QQ音乐", "QQMusic"), 30);
        assert_eq!(score("winword", "Word", "WINWORD"), 75);
        // Not from the middle of a word, not by one letter, and a fitting
        // name counts for more.
        assert_eq!(score("pad", "记事本", "WindowsNotepad"), 0);
        assert_eq!(score("c", "计算器", "WindowsCalculator"), 0);
        assert_eq!(score("note", "Notes", "WindowsNotepad"), 80);
        assert_eq!(score("x", "Y", ""), 0);
    }

    #[test]
    fn the_app_that_is_meant_comes_first() {
        // Of (name, program), the best match and the first in the alphabet.
        let first = |query: &str, apps: &[(&'static str, &str)]| {
            let query = Query::new(query);
            let scored = apps.iter().map(|&(name, program)| {
                let score = AppKeys::new(name, program).score(&query);
                (std::cmp::Reverse(score), name)
            });
            scored.min().unwrap().1
        };
        // The build tools alone have six shortcuts "… for VS 2022".
        let vs = [
            ("Developer Command Prompt for VS 2022", ""),
            ("x64 Native Tools Command Prompt for VS 2022", ""),
            ("Visual Studio Code", "Code"),
        ];
        assert_eq!(first("vs", &vs), "Visual Studio Code");
        let cmd = [("Git CMD", "git-cmd"), ("命令提示符", "cmd")];
        assert_eq!(first("cmd", &cmd), "命令提示符");
        let photos = [("Adobe Photoshop 2025", "Photoshop"), ("照片", "Photos")];
        assert_eq!(first("photos", &photos), "照片");
        let inside = [
            ("Git Bash", "git-bash"),
            ("Paint", "Paint"),
            ("Android Studio", "studio64"),
            ("Adobe Illustrator 2025", "Illustrator"),
        ];
        assert_eq!(first("as", &inside), "Android Studio");
        assert_eq!(first("ai", &inside), "Adobe Illustrator 2025");
        // A word of the name still beats initials further back.
        let chrome = [("Google Chrome", "chrome"), ("Edge", "msedge")];
        assert_eq!(first("chrome", &chrome), "Google Chrome");
        let wps = [
            ("WPS Office", "ksolaunch"),
            ("Windows PowerShell", "powershell"),
        ];
        assert_eq!(first("wps", &wps), "WPS Office");
    }

    #[test]
    fn odd_queries_and_names() {
        assert_eq!(score("++", "微信"), 0);
        assert_eq!(score("a", ""), 0);
        assert_eq!(score("ab", "É a b"), 40);
        let long = "a".repeat(500);
        assert_eq!(score(&long, "a a a a"), 0);
    }

    #[test]
    fn a_second_name_finds_the_app_too() {
        let app = AppKeys::new("控制面板", "").or_name(Some("Control Panel"));
        for query in ["控制", "kzmb", "kongzhi", "control panel", "control"] {
            assert!(app.score(&Query::new(query)) >= 50, "{query}");
        }
        assert_eq!(app.name, "控制面板");
        assert_eq!(app.score(&Query::new("cmd")), 0);
    }
}
