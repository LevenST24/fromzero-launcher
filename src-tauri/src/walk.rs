//! Finds files by name. The folders are read once each time the launcher is
//! open, nearest first, by a thread of their own; every search looks through
//! what has been read so far, so typing on does not start over.

use crate::commands::{clean_path_str, is_folder, is_link, visible_entry, IGNORED_DIRS};
use crate::matching::FileQuery;
use std::collections::{BinaryHeap, HashSet, VecDeque};
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

/// Most files are in the folders down to this depth, so a search waits for these
/// if that does not take long.
const NEAR: usize = 3;
/// A disk that has to wake up, or thousands of folders on a hard disk, take many
/// times this long. Until then the user would see nothing, and Enter wait.
const PATIENCE: Duration = Duration::from_secs(1);
/// With no file at all until then: longer, as the page would go on to offer a
/// search on the web, and Enter would take that.
const PATIENCE_WITHOUT: Duration = Duration::from_secs(3);
/// The near folders have been read and hold no such file: hardly any search
/// finds one further down, and the web is what is left to offer.
const PATIENCE_FOR_FAR: Duration = Duration::from_millis(300);
/// Enough for the user's own files; keeps the memory in bounds on a drive with
/// millions of files.
const MOST_ENTRIES: usize = 300_000;
/// The near folders may hold more than that, but not without end either.
const MOST_NEAR_ENTRIES: usize = 1_000_000;

/// What is kept of a file's metadata: all of it would take most of the memory.
#[derive(Clone, Copy)]
pub struct Facts {
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

impl From<&Metadata> for Facts {
    fn from(metadata: &Metadata) -> Self {
        Self {
            is_dir: is_folder(metadata.file_type()),
            size: metadata.len(),
            modified: metadata.modified().ok(),
        }
    }
}

struct Entry {
    name: Box<str>,
    facts: Facts,
}

struct Folder {
    path: PathBuf,
    /// The folder itself, if the search starts there: no other one lists it.
    itself: Option<Entry>,
    entries: Vec<Entry>,
}

/// What an answer rests on. The next one comes with the next stage.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    /// No file yet.
    Nothing,
    /// Files, but not all near folders have been read.
    Early,
    /// Files, and all near folders have been read.
    Near,
    /// Everything has been read.
    Done,
    /// No more results will follow, but the scan ran out of time or space.
    Limited,
}

#[derive(Clone, Copy, Default)]
struct Progress {
    near_done: bool,
    done: bool,
    limited: bool,
}

impl Progress {
    fn stage(self, found: bool) -> Stage {
        match (self.done, found) {
            (true, _) if self.limited => Stage::Limited,
            (true, _) => Stage::Done,
            (false, false) => Stage::Nothing,
            (false, true) if self.near_done => Stage::Near,
            (false, true) => Stage::Early,
        }
    }
}

impl Folder {
    /// Its own entry comes last.
    fn entry(&self, i: usize) -> Option<&Entry> {
        self.entries.get(i).or(self.itself.as_ref())
    }
}

/// Under the name that Windows shows: 下载 for "Downloads".
fn folder_itself(path: &Path) -> Option<Entry> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    let facts = Facts::from(&path.metadata().ok()?);
    #[cfg(target_os = "windows")]
    let name = crate::shell::ShortcutReader::new()
        .and_then(|reader| reader.shown_name(path))
        .unwrap_or(name);
    Some(Entry {
        name: name.into(),
        facts,
    })
}

#[derive(Default)]
struct Read {
    folders: Vec<Arc<Folder>>,
    progress: Progress,
}

pub struct Found {
    pub name: String,
    pub path: PathBuf,
    pub facts: Facts,
}

/// The same for every way to write a path; Windows ignores the case.
fn key(path: &Path) -> PathBuf {
    path.to_string_lossy().to_lowercase().into()
}

#[derive(Default)]
struct Shared {
    read: Mutex<Read>,
    more: Condvar,
    stop: AtomicBool,
}

impl Shared {
    fn read(&self) -> MutexGuard<'_, Read> {
        self.read.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// True if the budget left part of a directory or a queued folder unread.
    fn walk(&self, roots: Vec<PathBuf>, time: Duration) -> bool {
        let started = Instant::now();
        let mut count = 0;
        // Many people have moved Documents or Downloads to another drive, which
        // is searched as well: each file is to be found once. Also if a
        // junction leads there.
        let mut started_from = HashSet::new();
        let mut listed = HashSet::new();
        let mut queue = VecDeque::new();
        for root in roots {
            let real = match root.canonicalize() {
                Ok(real) => clean_path_str(real.to_string_lossy().into_owned()).into(),
                Err(_) => root.clone(),
            };
            if started_from.insert(key(&real)) {
                started_from.insert(key(&root));
                listed.insert(key(&root));
                queue.push_back((root, 0));
            }
        }
        while let Some((path, depth)) = queue.pop_front() {
            if self.stop.load(Ordering::Relaxed) {
                return false;
            }
            if count >= MOST_NEAR_ENTRIES {
                return true;
            }
            if depth > NEAR {
                if started.elapsed() > time || count >= MOST_ENTRIES {
                    return true;
                }
                if !self.read().progress.near_done {
                    self.read().progress.near_done = true;
                    self.more.notify_all();
                }
            }
            let Ok(dir) = std::fs::read_dir(&path) else {
                continue;
            };
            let mut entries = Vec::new();
            let mut limited = false;
            for entry in dir.flatten() {
                if self.stop.load(Ordering::Relaxed) {
                    return false;
                }
                if count + entries.len() == MOST_NEAR_ENTRIES {
                    limited = true;
                    break;
                }
                let Some((name, metadata)) = visible_entry(&entry) else {
                    continue;
                };
                if is_link(&metadata) || IGNORED_DIRS.iter().any(|d| d.eq_ignore_ascii_case(&name))
                {
                    continue;
                }
                if metadata.is_dir() {
                    let path = entry.path();
                    if listed.contains(&key(&path)) {
                        continue;
                    }
                    if !started_from.contains(&key(&path)) {
                        queue.push_back((path, depth + 1));
                    }
                }
                entries.push(Entry {
                    name: name.into(),
                    facts: Facts::from(&metadata),
                });
            }
            // Many a folder is small, and there are a lot of them.
            entries.shrink_to_fit();
            count += entries.len();
            let itself = (depth == 0).then(|| folder_itself(&path)).flatten();
            self.read().folders.push(Arc::new(Folder {
                path,
                itself,
                entries,
            }));
            self.more.notify_all();
            if limited {
                return true;
            }
        }
        false
    }
}

/// The reading stops when this is dropped.
pub struct Walk(Arc<Shared>);

impl Drop for Walk {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::Relaxed);
    }
}

impl Walk {
    /// Reads the folders below `roots`, for `time` once the near ones are done.
    pub fn start(roots: Vec<PathBuf>, time: Duration) -> Arc<Self> {
        let shared = Arc::new(Shared::default());
        let walker = Arc::clone(&shared);
        std::thread::spawn(move || {
            let limited = walker.walk(roots, time);
            let mut read = walker.read();
            read.progress = Progress {
                near_done: true,
                done: true,
                limited,
            };
            walker.more.notify_all();
        });
        Arc::new(Self(shared))
    }

    /// The best `most` files, and what that rests on: a stage beyond `after`.
    /// Only the first answer, `after` none, may come without a file before
    /// everything has been read.
    pub fn search(
        &self,
        query: &str,
        most: usize,
        after: Option<Stage>,
        cancelled: impl Fn() -> bool,
    ) -> (Vec<Found>, Stage) {
        let query = FileQuery::new(query);
        if query.is_empty() {
            return (Vec::new(), Stage::Done);
        }
        let started = Instant::now();
        let enough = |progress: Progress, found: bool| {
            let stage = progress.stage(found);
            let patience = match stage {
                Stage::Done | Stage::Limited => return true,
                // The first file to turn up may not be the best.
                Stage::Near if after == Some(Stage::Nothing) => PATIENCE,
                Stage::Near => Duration::ZERO,
                Stage::Nothing if progress.near_done => PATIENCE_FOR_FAR,
                Stage::Nothing => PATIENCE_WITHOUT,
                _ => PATIENCE,
            };
            after.map_or(true, |after| stage > after) && started.elapsed() >= patience
        };
        // Of names that fit equally well, folders first, then what was changed
        // last: of 300 screenshots, the one just taken. The numbers at the end
        // are the place in the folders read so far.
        use std::cmp::Reverse;
        type Hit = (u8, bool, Reverse<Option<SystemTime>>, String, usize, usize);
        // A broad query may match every name in a warm walk. Only keep the
        // best rows, even while scanning a single very large folder.
        let mut hits: BinaryHeap<Hit> = BinaryHeap::new();
        let mut folders: Vec<Arc<Folder>> = Vec::new();
        let reached = loop {
            let seen = folders.len();
            let progress = {
                let mut read = self.0.read();
                while read.folders.len() == seen
                    && !cancelled()
                    && !enough(read.progress, !hits.is_empty())
                {
                    let tick = Duration::from_millis(20);
                    read = match self.0.more.wait_timeout(read, tick) {
                        Ok((read, _)) => read,
                        Err(e) => e.into_inner().0,
                    };
                }
                folders.extend_from_slice(&read.folders[seen..]);
                read.progress
            };
            for (at, folder) in folders.iter().enumerate().skip(seen) {
                for i in 0..=folder.entries.len() {
                    if i % 256 == 0 && cancelled() {
                        return (Vec::new(), Stage::Done);
                    }
                    let Some(entry) = folder.entry(i) else {
                        continue;
                    };
                    let is_dir = entry.facts.is_dir;
                    let mut rank = query.rank(&entry.name, is_dir);
                    if i == folder.entries.len() {
                        // Its name on the disk is right as well.
                        let name = folder.path.file_name().unwrap_or_default();
                        let other = query.rank(&name.to_string_lossy(), is_dir);
                        rank = rank.into_iter().chain(other).min();
                    }
                    if let Some(rank) = rank {
                        let changed = Reverse(entry.facts.modified);
                        let hit = (rank, !is_dir, changed, entry.name.to_lowercase(), at, i);
                        if hits.len() < most {
                            hits.push(hit);
                        } else if let Some(mut worst) = hits.peek_mut() {
                            if hit < *worst {
                                *worst = hit;
                            }
                        }
                    }
                }
            }
            if cancelled() || enough(progress, !hits.is_empty()) {
                break progress.stage(!hits.is_empty());
            }
        };
        let found = hits
            .into_sorted_vec()
            .into_iter()
            .filter_map(|(.., at, i)| {
                let folder = &folders[at];
                let entry = folder.entry(i)?;
                Some(Found {
                    name: entry.name.to_string(),
                    path: match folder.entries.get(i) {
                        Some(_) => folder.path.join(&*entry.name),
                        None => folder.path.clone(),
                    },
                    facts: entry.facts,
                })
            });
        (found.collect(), reached)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHOLE: Option<Stage> = Some(Stage::Near);

    struct Tree(PathBuf);

    impl Tree {
        fn new(label: &str, files: &[&str]) -> Self {
            let dir = std::env::temp_dir().join(format!("fz-walk-{label}-{}", std::process::id()));
            for file in files {
                let path = dir.join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, b"x").unwrap();
            }
            let tree = Self(dir);
            for file in files {
                tree.changed(file, 0);
            }
            tree
        }

        /// Dates the last change of a file.
        fn changed(&self, file: &str, day: u64) {
            let time = SystemTime::UNIX_EPOCH + Duration::from_secs(86400 * (20_000 + day));
            let file = std::fs::File::options()
                .append(true)
                .open(self.0.join(file));
            file.unwrap().set_modified(time).unwrap();
        }

        fn walk(&self) -> Arc<Walk> {
            Walk::start(vec![self.0.clone()], Duration::from_secs(60))
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn names(walk: &Walk, query: &str) -> Vec<String> {
        let (found, stage) = walk.search(query, 30, WHOLE, || false);
        assert_eq!(stage, Stage::Done);
        found.into_iter().map(|file| file.name).collect()
    }

    #[test]
    fn the_budget_can_end_a_walk_before_the_last_folder() {
        let tree = Tree::new("budget", &["a/b/c/d/needle.txt", "near.txt"]);
        let walk = Walk::start(vec![tree.0.clone()], Duration::ZERO);
        let (found, stage) = walk.search("needle", 30, WHOLE, || false);
        assert!(found.is_empty());
        assert_eq!(stage, Stage::Limited);
        let (found, stage) = walk.search("near", 30, WHOLE, || false);
        assert_eq!(stage, Stage::Limited);
        assert_eq!(found[0].name, "near.txt");
        assert_eq!(names(&tree.walk(), "needle"), ["needle.txt"]);
    }

    #[test]
    fn files_are_found_at_any_depth_but_not_in_build_folders() {
        let tree = Tree::new(
            "deep",
            &[
                "a/b/c/d/e/f/Match.txt",
                "node_modules/match.js",
                "a/Build/match.txt",
                ".git/match",
                "$private/match.txt",
            ],
        );
        let walk = tree.walk();
        let (found, stage) = walk.search("match", 30, WHOLE, || false);
        assert_eq!(stage, Stage::Done);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, tree.0.join("a/b/c/d/e/f/Match.txt"));
        // The folders are read once: a second search sees the same files.
        std::fs::write(tree.0.join("match2.txt"), b"x").unwrap();
        assert_eq!(names(&walk, "match"), ["Match.txt"]);
        assert_eq!(names(&tree.walk(), "match"), ["Match.txt", "match2.txt"]);
    }

    #[test]
    fn a_folder_that_is_searched_anyway_is_not_searched_again_on_its_drive() {
        let tree = Tree::new("moved", &["Documents/a/report.txt", "x/report.txt"]);
        let documents = tree.0.join("Documents");
        let roots = vec![documents.clone(), tree.0.clone(), documents];
        let walk = Walk::start(roots, Duration::from_secs(60));
        assert_eq!(names(&walk, "report"), ["report.txt", "report.txt"]);
        // The folder itself is still there to be found.
        assert_eq!(names(&walk, "documents"), ["Documents"]);
    }

    #[test]
    fn the_folders_searched_are_found_by_both_of_their_names() {
        let tree = Tree::new("own", &["Downloads/a.txt", "Downloads/downloads.txt"]);
        let downloads = tree.0.join("Downloads");
        // Once, also if it is on a drive that is searched too.
        for roots in [
            vec![downloads.clone()],
            vec![downloads.clone(), tree.0.clone()],
        ] {
            let walk = Walk::start(roots, Duration::from_secs(60));
            let (found, _) = walk.search("downloads", 30, WHOLE, || false);
            let paths: Vec<_> = found.iter().map(|file| file.path.as_path()).collect();
            assert_eq!(paths, [&*downloads, &*downloads.join("downloads.txt")]);
        }

        // As on a Chinese Windows.
        let shared = Shared::default();
        shared.read().folders.push(Arc::new(Folder {
            itself: Some(Entry {
                name: "下载".into(),
                facts: Facts::from(&downloads.metadata().unwrap()),
            }),
            path: downloads.clone(),
            entries: Vec::new(),
        }));
        shared.read().progress.done = true;
        let walk = Walk(Arc::new(shared));
        for query in ["下载", "xiazai", "xz", "downloads", "down"] {
            let (found, _) = walk.search(query, 30, WHOLE, || false);
            assert_eq!(found.len(), 1, "{query}");
            assert_eq!(found[0].name, "下载");
            assert_eq!(found[0].path, downloads);
        }
        assert!(names(&walk, "图片").is_empty());
    }

    #[test]
    fn the_best_names_come_first_wherever_they_are() {
        let old: Vec<_> = (0..45).map(|i| format!("old_xreport{i}.txt")).collect();
        let mut files: Vec<_> = old.iter().map(String::as_str).collect();
        files.extend([
            "a/b/c/d/Report.docx",
            "a/b/report 2025.pdf",
            "a/my report.txt",
            "a/reports/x",
        ]);
        let tree = Tree::new("rank", &files);
        let found = names(&tree.walk(), "report");
        assert_eq!(found.len(), 30);
        assert_eq!(
            found[..5],
            [
                "Report.docx",
                "reports",
                "report 2025.pdf",
                "my report.txt",
                "old_xreport0.txt"
            ]
        );
    }

    #[test]
    fn of_equally_good_names_the_last_changed_comes_first() {
        let shots: Vec<_> = (0..60)
            .map(|day| {
                format!(
                    "屏幕截图/屏幕截图 2025-{:02}-{:02}.png",
                    day / 28 + 1,
                    day % 28 + 1
                )
            })
            .collect();
        let photos: Vec<_> = (0..60).map(|i| format!("DCIM/IMG_{i:04}.jpg")).collect();
        let mut files: Vec<_> = shots.iter().chain(&photos).map(String::as_str).collect();
        files.extend([
            "合同.docx",
            "合同 旧版.docx",
            "旧项目/main.py",
            "a/b/新项目/main.py",
        ]);
        let tree = Tree::new("last", &files);
        for (day, file) in (1..).zip(&shots).chain((1..).zip(&photos)) {
            tree.changed(file, day);
        }
        tree.changed("合同 旧版.docx", 90);
        tree.changed("a/b/新项目/main.py", 90);
        let walk = tree.walk();
        // The folder, then the newest.
        let found = names(&walk, "屏幕截图");
        assert_eq!(
            found[..3],
            [
                "屏幕截图",
                "屏幕截图 2025-03-04.png",
                "屏幕截图 2025-03-03.png"
            ]
        );
        assert_eq!(names(&walk, "img")[0], "IMG_0059.jpg");
        // The exact name still wins over a newer file.
        assert_eq!(names(&walk, "合同"), ["合同.docx", "合同 旧版.docx"]);
        let (found, _) = walk.search("main", 30, WHOLE, || false);
        assert_eq!(found[0].path, tree.0.join("a/b/新项目/main.py"));
    }

    /// A disk that takes its time: the test says when what has been read.
    #[test]
    fn a_slow_disk_keeps_nobody_waiting() {
        let tree = Tree::new(
            "slow",
            &["Desktop/notes.txt", "Pictures/my cat.txt", "x/cat.txt"],
        );
        let shared = Arc::new(Shared::default());
        let walk = Walk(Arc::clone(&shared));
        let read = |folder: &str| {
            let path = tree.0.join(folder);
            let entries = std::fs::read_dir(&path).unwrap().flatten();
            let entries = entries
                .map(|entry| Entry {
                    name: entry.file_name().to_string_lossy().into(),
                    facts: Facts::from(&entry.metadata().unwrap()),
                })
                .collect();
            shared.read().folders.push(Arc::new(Folder {
                path,
                itself: None,
                entries,
            }));
            shared.more.notify_all();
        };
        let search = |after| {
            let started = Instant::now();
            // A page that is told nothing would wait for ever.
            let hopeless = || started.elapsed() > Duration::from_secs(20);
            let (found, stage) = walk.search("cat", 30, after, hopeless);
            assert!(!hopeless());
            let names: Vec<_> = found.into_iter().map(|file| file.name).collect();
            (names, stage)
        };
        read("Desktop");
        // Not there, and little hope for the folders further down.
        shared.read().progress.near_done = true;
        let started = Instant::now();
        assert_eq!(search(None), (vec![], Stage::Nothing));
        assert!(started.elapsed() < PATIENCE);
        shared.read().progress.near_done = false;
        // Nothing yet, but the page can offer to search the web.
        assert_eq!(search(None), (vec![], Stage::Nothing));
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(100));
                read("Pictures");
            });
            let first = search(Some(Stage::Nothing));
            assert_eq!(first, (vec!["my cat.txt".into()], Stage::Early));
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(100));
                read("x");
                shared.read().progress.near_done = true;
                shared.more.notify_all();
            });
            let both = vec!["cat.txt".to_string(), "my cat.txt".to_string()];
            // Better ones at once, also for a search that begins now.
            assert_eq!(search(Some(Stage::Early)), (both.clone(), Stage::Near));
            assert_eq!(search(None), (both.clone(), Stage::Near));
            shared.read().progress.done = true;
            assert_eq!(search(WHOLE), (both, Stage::Done));
        });
    }

    #[test]
    fn a_cancelled_search_ends_at_once_and_the_reading_goes_on() {
        let tree = Tree::new("cancel", &["a/b/c/d/当前.txt"]);
        let walk = tree.walk();
        let (found, _) = walk.search("当前", 30, WHOLE, || true);
        assert!(found.is_empty());
        assert_eq!(names(&walk, "当前"), ["当前.txt"]);
    }
}
