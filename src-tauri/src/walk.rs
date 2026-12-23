//! Finds files by name. The folders are read once each time the launcher is
//! open, nearest first, by a thread of their own; every search looks through
//! what has been read so far, so typing on does not start over.

use crate::commands::{clean_path_str, is_link, visible_entry, IGNORED_DIRS};
use crate::matching::FileQuery;
use std::collections::{HashSet, VecDeque};
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// A search waits until the folders down to this depth have been read, since
/// that is where most files are.
const NEAR: usize = 3;
/// Enough for the user's own files; keeps the memory in bounds on a drive with
/// millions of files.
const MOST_ENTRIES: usize = 300_000;

struct Entry {
    name: Box<str>,
    metadata: Metadata,
}

struct Folder {
    path: PathBuf,
    entries: Vec<Entry>,
}

#[derive(Default)]
struct Read {
    folders: Vec<Arc<Folder>>,
    near_done: bool,
    done: bool,
}

pub struct Found {
    pub name: String,
    pub path: PathBuf,
    pub metadata: Metadata,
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

    fn walk(&self, roots: Vec<PathBuf>, time: Duration) {
        let started = Instant::now();
        let mut left = MOST_ENTRIES;
        // Many people have moved Documents or Downloads to another drive, which
        // is searched as well: each file is to be found once. Also if a
        // junction leads there.
        let mut started_from = HashSet::new();
        let mut queue = VecDeque::new();
        for root in roots {
            let real = match root.canonicalize() {
                Ok(real) => clean_path_str(real.to_string_lossy().into_owned()).into(),
                Err(_) => root.clone(),
            };
            if started_from.insert(key(&real)) {
                started_from.insert(key(&root));
                queue.push_back((root, 0));
            }
        }
        while let Some((path, depth)) = queue.pop_front() {
            if self.stop.load(Ordering::Relaxed) {
                break;
            }
            if depth > NEAR {
                if started.elapsed() > time || left == 0 {
                    break;
                }
                if !self.read().near_done {
                    self.read().near_done = true;
                    self.more.notify_all();
                }
            }
            let Ok(dir) = std::fs::read_dir(&path) else {
                continue;
            };
            let mut entries = Vec::new();
            for entry in dir.flatten() {
                if self.stop.load(Ordering::Relaxed) {
                    return;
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
                    if !started_from.contains(&key(&path)) {
                        queue.push_back((path, depth + 1));
                    }
                }
                entries.push(Entry {
                    name: name.into(),
                    metadata,
                });
            }
            left = left.saturating_sub(entries.len());
            self.read().folders.push(Arc::new(Folder { path, entries }));
            self.more.notify_all();
        }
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
            walker.walk(roots, time);
            let mut read = walker.read();
            read.near_done = true;
            read.done = true;
            walker.more.notify_all();
        });
        Arc::new(Self(shared))
    }

    /// The best `most` files, and whether that is final. Without `wait` the
    /// answer comes as soon as the near folders have been read; if they hold
    /// nothing, a little later.
    pub fn search(
        &self,
        query: &str,
        most: usize,
        wait: bool,
        cancelled: impl Fn() -> bool,
    ) -> (Vec<Found>, bool) {
        const PATIENCE: Duration = Duration::from_secs(1);
        let query = FileQuery::new(query);
        if query.is_empty() {
            return (Vec::new(), true);
        }
        let started = Instant::now();
        // Rank and place in the folders read so far.
        let mut hits: Vec<(u8, bool, String, usize, usize)> = Vec::new();
        let mut folders: Vec<Arc<Folder>> = Vec::new();
        let complete = loop {
            let seen = folders.len();
            let (near_done, done) = {
                let mut read = self.0.read();
                while read.folders.len() == seen && !read.done {
                    let now = !wait && read.near_done;
                    if cancelled() || now && (!hits.is_empty() || started.elapsed() > PATIENCE) {
                        break;
                    }
                    let tick = Duration::from_millis(20);
                    read = match self.0.more.wait_timeout(read, tick) {
                        Ok((read, _)) => read,
                        Err(e) => e.into_inner().0,
                    };
                }
                folders.extend_from_slice(&read.folders[seen..]);
                (read.near_done, read.done)
            };
            for (at, folder) in folders.iter().enumerate().skip(seen) {
                if cancelled() {
                    return (Vec::new(), true);
                }
                for (i, entry) in folder.entries.iter().enumerate() {
                    let is_dir = entry.metadata.is_dir();
                    if let Some(rank) = query.rank(&entry.name, is_dir) {
                        hits.push((rank, !is_dir, entry.name.to_lowercase(), at, i));
                    }
                }
            }
            // Keep only what can still be shown.
            if hits.len() > 50 * most || done {
                hits.sort_unstable();
                hits.truncate(most);
            }
            if done || cancelled() {
                break done;
            }
            if !wait && near_done && (!hits.is_empty() || started.elapsed() > PATIENCE) {
                break false;
            }
        };
        hits.sort_unstable();
        let found = hits.into_iter().take(most).map(|(_, _, _, at, i)| {
            let entry = &folders[at].entries[i];
            Found {
                name: entry.name.to_string(),
                path: folders[at].path.join(&*entry.name),
                metadata: entry.metadata.clone(),
            }
        });
        (found.collect(), complete)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tree(PathBuf);

    impl Tree {
        fn new(label: &str, files: &[&str]) -> Self {
            let dir = std::env::temp_dir().join(format!("fz-walk-{label}-{}", std::process::id()));
            for file in files {
                let path = dir.join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, b"x").unwrap();
            }
            Self(dir)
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
        let (found, complete) = walk.search(query, 30, true, || false);
        assert!(complete);
        found.into_iter().map(|file| file.name).collect()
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
        let (found, complete) = walk.search("match", 30, true, || false);
        assert!(complete);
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
    fn a_cancelled_search_ends_at_once_and_the_reading_goes_on() {
        let tree = Tree::new("cancel", &["a/b/c/d/当前.txt"]);
        let walk = tree.walk();
        let (found, _) = walk.search("当前", 30, true, || true);
        assert!(found.is_empty());
        assert_eq!(names(&walk, "当前"), ["当前.txt"]);
    }
}
