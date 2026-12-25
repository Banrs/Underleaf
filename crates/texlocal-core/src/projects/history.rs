use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};
use std::io::ErrorKind;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, mpsc};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{fs, iter};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::files::{Planned, inside, remove_links, write_all};
use super::tree::{listed, shown, walk};
use super::{MAX_FILES, read_capped, skip_unreadable};
use crate::atomic::{self, Flush};
use crate::error::CoreError;
use crate::messages;
use crate::paths::{Project, safe_write_path, within};
use crate::stamp::Kept;

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
pub(crate) const MAX_KEPT: u64 = 20 << 20;

fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_millis() as i64)
}

pub(crate) enum Taken {
    Auto,
    Before(Reason),
    Named(String),
}

/// The files a project holds, each by the hash of its content.
type Files = BTreeMap<String, String>;

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Reason {
    #[schemars(title = "Before Replace All")]
    ReplaceAll,
    #[schemars(title = "Before Rename")]
    Rename,
    #[schemars(title = "Before Adding a Package")]
    AddPackage,
    #[schemars(title = "Before Restore")]
    Restore,
    #[schemars(title = "Before Adding a Citation")]
    AddCitation,
    #[schemars(title = "Before Tidying the Bibliography")]
    TidyBibliography,
    #[schemars(title = "Before Importing References")]
    ImportReferences,
    #[schemars(title = "Before Turning a Comment into a Todo Note")]
    CommentAsTodo,
    #[schemars(title = "Before Changing Tagging")]
    Tagging,
    #[schemars(title = "Before an Agent’s Edits")]
    Agent,
    #[schemars(title = "Before a Pull")]
    Pull,
    #[schemars(title = "Before Discarding Changes")]
    Discard,
    #[schemars(title = "Before Aborting the Merge")]
    AbortMerge,
    #[schemars(title = "Before Changes from a Zip")]
    ZipChanges,
    #[schemars(title = "Before Changes from Outside TeXLocal")]
    BeforeOutside,
    #[schemars(title = "Changed Outside TeXLocal")]
    Outside,
    #[schemars(title = "Changed While TeXLocal Was Closed")]
    WhileClosed,
}

impl Reason {
    /// Its title, as the schema gives it and History shows it.
    fn title(&self) -> Option<String> {
        static TITLED: LazyLock<Value> = LazyLock::new(|| json!(schemars::schema_for!(Reason)));
        let titled = TITLED["oneOf"].as_array()?.iter();
        let mut titled = titled.filter(|one| one["const"] == json!(self));
        titled.next()?["title"].as_str().map(str::to_owned)
    }
}

#[derive(Serialize, Deserialize)]
struct Version {
    name: Option<String>,
    reason: Option<Reason>,
    files: Files,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    id: String,
    time: i64,
    name: Option<String>,
    reason: Option<Reason>,
    reason_title: Option<String>,
    changed: Vec<ChangedFile>,
}

#[derive(Serialize, JsonSchema)]
pub struct ChangedFile {
    path: String,
    change: ChangeKind,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ChangeKind {
    Added,
    Deleted,
    Changed,
}

pub(crate) struct History {
    dir: PathBuf,
    // Whether changes from outside TeXLocal have begun and not yet settled into a version.
    outside: Cell<bool>,
    // Whether versions were added since the last prune.
    added: Cell<bool>,
}

/// Holds two of the largest projects, as one snapshot past capacity would hash every file again.
static HASHES: Kept<Option<String>> = Kept::holding(2 * MAX_FILES);

pub(crate) type Job = Box<dyn FnOnce(&History) + Send>;

impl History {
    pub fn queue(project: &Project) -> mpsc::Sender<Job> {
        let (queue, jobs) = mpsc::channel::<Job>();
        let history = Self::at(project.history.clone());
        std::thread::Builder::new()
            .name("texlocal-history".into())
            .spawn(move || {
                for job in jobs {
                    let _ = catch_unwind(AssertUnwindSafe(|| {
                        job(&history);
                        // Pruning reads every version, so it follows the answer that may wait on the job.
                        if history.added.take() {
                            history.prune(now());
                        }
                    }));
                }
            })
            .expect("the history's thread starts");
        queue
    }

    fn at(dir: PathBuf) -> Self {
        let _ = remove_links(&dir);
        Self {
            dir,
            outside: Cell::new(false),
            added: Cell::new(false),
        }
    }

    fn objects(&self) -> PathBuf {
        self.dir.join("objects")
    }

    fn record(&self, id: i64) -> PathBuf {
        self.dir.join("snapshots").join(format!("{id}.json"))
    }

    fn ids(&self) -> Result<Vec<i64>, CoreError> {
        let Some(read) = skip_unreadable(fs::read_dir(self.dir.join("snapshots")))? else {
            return Ok(Vec::new());
        };
        let mut ids = Vec::new();
        for entry in read {
            let name = entry?.file_name();
            let id = name.to_str().and_then(|name| name.strip_suffix(".json"));
            ids.extend(id.and_then(|id| id.parse::<i64>().ok()));
        }
        ids.sort_unstable_by(|a, b| b.cmp(a));
        Ok(ids)
    }

    fn read(&self, id: i64) -> Result<Version, CoreError> {
        let gone = || CoreError::not_found(messages::version_gone());
        let bytes = skip_unreadable(fs::read(self.record(id)))?.ok_or_else(gone)?;
        serde_json::from_slice(&bytes).map_err(|err| CoreError::internal(messages::unexpected(err)))
    }

    fn write(&self, id: i64, snapshot: &Version) -> Result<(), CoreError> {
        let record = self.record(id);
        fs::create_dir_all(record.parent().expect("in the snapshots folder"))?;
        let bytes = serde_json::to_vec(snapshot);
        let bytes = bytes.map_err(|err| CoreError::internal(messages::unexpected(err)))?;
        atomic::write(&record, &bytes, Flush::Full)?;
        Ok(())
    }

    /// The project's files, or only those at or under the paths in `scope`.
    fn files_now(&self, project: &Project, scope: Option<&[String]>) -> Result<Files, CoreError> {
        let objects = self.objects();
        let mut files = Files::new();
        let near = |rel: &str| {
            scope.is_none_or(|paths| paths.iter().any(|p| within(rel, p) || within(p, rel)))
        };
        let keep = |rel: &str| shown(project, rel) && near(rel);
        for entry in walk(&project.root, keep, false) {
            let entry = entry?;
            let wanted = scope.is_none_or(|paths| paths.iter().any(|p| within(&entry.rel, p)));
            if entry.dir || !wanted {
                continue;
            }
            let kept = HASHES.get(&entry.path, |abs| store(&objects, abs))?;
            let hash = match kept.as_deref() {
                Some(hash) if !objects.join(hash).exists() => store(&objects, &entry.path)?,
                hash => hash.map(str::to_owned),
            };
            files.extend(hash.map(|hash| (entry.rel, hash)));
        }
        Ok(files)
    }

    /// The latest version that can be read.
    fn latest(&self) -> Result<Option<(i64, Version)>, CoreError> {
        let mut ids = self.ids()?.into_iter();
        Ok(ids.find_map(|id| Some((id, self.read(id).ok()?))))
    }

    fn add(&self, version: &Version) -> Result<i64, CoreError> {
        let id = (self.ids()?.first()).map_or(now(), |id| now().max(id + 1));
        self.write(id, version)?;
        self.added.set(true);
        Ok(id)
    }

    pub fn take(&self, project: &Project, taken: Taken) -> Result<Option<i64>, CoreError> {
        let latest = self.latest()?;
        let recent = |(id, _): &(i64, Version)| (0..=10 * MINUTE).contains(&(now() - id));
        if matches!(taken, Taken::Auto) && latest.as_ref().is_some_and(recent) {
            return Ok(None);
        }
        let files = self.files_now(project, None)?;
        let unchanged = latest.filter(|(_, last)| last.files == files);
        let (name, reason) = match (taken, unchanged) {
            (Taken::Auto, Some(_)) => return Ok(None),
            (Taken::Named(name), Some((id, last))) if last.name.is_none() => {
                let name = Some(name);
                self.write(id, &Version { name, ..last })?;
                return Ok(Some(id));
            }
            (Taken::Auto, None) => (None, None),
            (Taken::Before(reason), _) => (None, Some(reason)),
            (Taken::Named(name), _) => (Some(name), None),
        };
        let version = Version {
            name,
            reason,
            files,
        };
        self.add(&version).map(Some)
    }

    /// Keeps `files` as a version, unless the latest version holds them already.
    fn keep(&self, files: Files, reason: Reason) -> Result<(), CoreError> {
        if (self.latest()?).is_none_or(|(_, latest)| latest.files != files) {
            self.add(&Version {
                name: None,
                reason: Some(reason),
                files,
            })?;
        }
        Ok(())
    }

    // The working record: the project's files as TeXLocal last wrote or read them. It isn't listed; its objects are
    // stored, so the state before a change from outside can still be kept as a version once the disk has moved on.

    fn working_path(&self) -> PathBuf {
        self.dir.join("working.json")
    }

    fn working(&self) -> Option<Files> {
        let bytes = fs::read(self.working_path()).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn set_working(&self, files: &Files) -> Result<(), CoreError> {
        fs::create_dir_all(&self.dir)?;
        let bytes = serde_json::to_vec(files);
        let bytes = bytes.map_err(|err| CoreError::internal(messages::unexpected(err)))?;
        // Losing it costs at most a version of a change that wasn't from outside.
        atomic::write(&self.working_path(), &bytes, Flush::Ordered)?;
        Ok(())
    }

    /// The record, if there is one, and what it becomes with the files in `scope` as they are now.
    fn updated(
        &self,
        project: &Project,
        scope: Option<&[String]>,
    ) -> Result<(Option<Files>, Files), CoreError> {
        let working = self.working();
        // A first record is of every file, or the rest would later look like changes from outside.
        let scope = scope.filter(|_| working.is_some());
        let mut updated = self.files_now(project, scope)?;
        if let (Some(working), Some(paths)) = (&working, scope) {
            let others = working.iter();
            let others = others.filter(|(rel, _)| !paths.iter().any(|p| within(rel, p)));
            updated.extend(others.map(|(rel, hash)| (rel.clone(), hash.clone())));
        }
        Ok((working, updated))
    }

    /// Notes what TeXLocal itself wrote, at or under `paths`, so that it isn't taken for a change from outside.
    pub fn note(&self, project: &Project, paths: &[String]) -> Result<(), CoreError> {
        let (working, updated) = self.updated(project, Some(paths))?;
        if working.as_ref() == Some(&updated) {
            return Ok(());
        }
        self.set_working(&updated)
    }

    /// Looks for changes from outside TeXLocal at or under `scope`, or anywhere. The first of a burst keeps the files
    /// as they were before it as a version. Says whether anything changed.
    pub fn outside(&self, project: &Project, scope: Option<&[String]>) -> Result<bool, CoreError> {
        let (working, updated) = self.updated(project, scope)?;
        if working.as_ref() == Some(&updated) {
            return Ok(false);
        }
        let changed = working.is_some();
        if let Some(working) = working
            && !self.outside.replace(true)
        {
            self.keep(working, Reason::BeforeOutside)?;
        }
        self.set_working(&updated)?;
        Ok(changed)
    }

    /// Once changes from outside have been quiet a while, keeps the files as they are now as a version.
    pub fn settled(&self, project: &Project) -> Result<(), CoreError> {
        if self.outside.get() {
            self.outside(project, None)?;
            self.outside.set(false);
            self.keep(self.working().unwrap_or_default(), Reason::Outside)?;
        }
        Ok(())
    }

    /// On opening, keeps a version of what changed while the project was closed.
    pub fn opened(&self, project: &Project) -> Result<(), CoreError> {
        if self.outside(project, None)? {
            self.keep(self.working().unwrap_or_default(), Reason::WhileClosed)?;
        }
        self.outside.set(false);
        Ok(())
    }

    fn prune(&self, now: i64) {
        let Ok(ids) = self.ids() else {
            return;
        };
        let (mut periods, mut used, mut unread) = (HashSet::new(), HashSet::new(), false);
        for id in ids {
            let Ok(snapshot) = self.read(id) else {
                unread = true;
                continue;
            };
            let age = now - id;
            let kept = snapshot.name.is_some()
                || age <= DAY
                || age <= 7 * DAY && periods.insert((HOUR, id / HOUR))
                || age > 7 * DAY && age <= 90 * DAY && periods.insert((DAY, id / DAY));
            if kept || fs::remove_file(self.record(id)).is_err() {
                used.extend(snapshot.files.into_values());
            }
        }
        if unread {
            return;
        }
        used.extend(self.working().unwrap_or_default().into_values());
        let Ok(objects) = fs::read_dir(self.objects()) else {
            return;
        };
        for entry in objects.flatten() {
            if !used.contains(entry.file_name().to_string_lossy().as_ref()) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    /// The versions from the newest, each with what it changed since the one before it.
    fn snapshots(&self) -> Result<impl Iterator<Item = Snapshot>, CoreError> {
        let versions = self.ids()?.into_iter();
        let mut versions = versions.filter_map(|id| Some((id, self.read(id).ok()?)));
        let mut next = versions.next();
        Ok(iter::from_fn(move || {
            let (id, version) = next.take()?;
            next = versions.next();
            let before = next.as_ref().map(|(_, before)| &before.files);
            Some(Snapshot {
                id: id.to_string(),
                time: id,
                name: version.name,
                reason_title: version.reason.as_ref().and_then(Reason::title),
                reason: version.reason,
                changed: changes(before.unwrap_or(&Files::new()), &version.files),
            })
        }))
    }

    pub fn list(&self) -> Result<Vec<Snapshot>, CoreError> {
        Ok(self.snapshots()?.collect())
    }

    pub fn newest(&self) -> Result<Option<Snapshot>, CoreError> {
        Ok(self.snapshots()?.next())
    }

    pub fn files(
        &self,
        id: &str,
        chosen: impl Fn(&str) -> bool,
    ) -> Result<Vec<(String, Vec<u8>)>, CoreError> {
        let id = id
            .parse()
            .map_err(|_| CoreError::bad_request(messages::bad_version_id()));
        let snapshot = self.read(id?)?;
        // A history can arrive with the project, so what it says is taken only as TeXLocal would have written it.
        let ours = |path: &str| path.split('/').all(|name| !name.is_empty() && listed(name));
        let files = snapshot.files.into_iter();
        let files = files.filter(|(path, _)| ours(path) && chosen(path));
        let objects = self.objects();
        let read = |(path, hash): (String, String)| {
            let bytes = read_capped(&objects.join(&hash), MAX_KEPT)?;
            let bytes = bytes.filter(|bytes| crate::sha256(bytes) == hash);
            let gone = || CoreError::not_found(messages::version_gone());
            Ok((path, bytes.ok_or_else(gone)?))
        };
        files.map(read).collect()
    }
}

/// Keeps a new project's files as its first version, under a name.
pub(crate) fn first_version(project: &Project, name: String) -> Result<(), CoreError> {
    let history = History::at(project.history.clone());
    history.take(project, Taken::Named(name)).map(drop)
}

fn changes(before: &Files, after: &Files) -> Vec<ChangedFile> {
    let gone = before.keys().filter(|path| !after.contains_key(*path));
    let now = after
        .iter()
        .filter_map(|(path, hash)| match before.get(path) {
            None => Some((path, ChangeKind::Added)),
            Some(was) => (was != hash).then_some((path, ChangeKind::Changed)),
        });
    let changed = gone.map(|path| (path, ChangeKind::Deleted)).chain(now);
    let changed = changed.map(|(path, change)| ChangedFile {
        path: path.clone(),
        change,
    });
    let mut changed: Vec<_> = changed.collect();
    changed.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    changed
}

fn store(objects: &Path, abs: &Path) -> Result<Option<String>, CoreError> {
    let Some(bytes) = read_capped(abs, MAX_KEPT)? else {
        return Ok(None);
    };
    let hash = crate::sha256(&bytes);
    let object = objects.join(&hash);
    if !object.exists() {
        fs::create_dir_all(objects)?;
        atomic::write(&object, &bytes, Flush::Ordered)?;
    }
    Ok(Some(hash))
}

pub(crate) fn put_back(
    project: &Project,
    files: Vec<(String, Vec<u8>)>,
) -> Result<Vec<String>, CoreError> {
    write_all(files, |(rel, bytes)| {
        let abs = safe_write_path(project, &rel)?;
        if !inside(&project.root, &abs)
            || fs::metadata(&abs).is_ok_and(|meta| meta.len() > MAX_KEPT)
        {
            return Ok(None);
        }
        let was = match fs::read(&abs) {
            Err(err) if err.kind() == ErrorKind::NotFound => None,
            read => Some(read?),
        };
        let changed = was.as_ref() != Some(&bytes);
        Ok(changed.then_some(Planned {
            abs,
            bytes,
            was,
            done: rel,
        }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_has_the_title_its_schema_gives() {
        assert_eq!(Reason::Agent.title().unwrap(), "Before an Agent’s Edits");
        assert_eq!(
            Reason::WhileClosed.title().unwrap(),
            "Changed While TeXLocal Was Closed"
        );
    }

    #[test]
    fn pruning_keeps_named_and_recent_versions_then_one_an_hour_then_one_a_day() {
        let dir = tempfile::tempdir().unwrap();
        let history = History::at(dir.path().into());
        let now = 1000 * DAY;
        let versions = [
            ("recent", now - HOUR, None),
            ("hour", now - 2 * DAY - 10 * MINUTE, None),
            ("same-hour", now - 2 * DAY - 20 * MINUTE, None),
            ("day", now - 30 * DAY - HOUR, None),
            ("same-day", now - 30 * DAY - 2 * HOUR, None),
            ("old", now - 100 * DAY, None),
            ("named", now - 100 * DAY - 1, Some("Draft")),
        ];
        fs::create_dir_all(history.objects()).unwrap();
        fs::write(history.objects().join("loose"), "").unwrap();
        for (object, id, name) in versions {
            fs::write(history.objects().join(object), "").unwrap();
            let files = BTreeMap::from([("main.tex".to_owned(), object.to_owned())]);
            let snapshot = Version {
                name: name.map(str::to_owned),
                reason: None,
                files,
            };
            history.write(id, &snapshot).unwrap();
        }
        history.prune(now);
        let kept = [versions[0].1, versions[1].1, versions[3].1, versions[6].1];
        assert_eq!(history.ids().unwrap(), kept);
        let objects = fs::read_dir(history.objects()).unwrap();
        let mut objects: Vec<_> = objects.map(|entry| entry.unwrap().file_name()).collect();
        objects.sort_unstable();
        assert_eq!(objects, ["day", "hour", "named", "recent"]);
    }

    fn project(dir: &Path) -> Project {
        let root = dir.join("P");
        fs::create_dir(&root).unwrap();
        for file in ["main.tex", "ch.tex"] {
            fs::write(root.join(file), file).unwrap();
        }
        Project {
            settings: dir.join("settings"),
            ui: dir.join("ui"),
            build: dir.join("build"),
            history: dir.join("history"),
            root,
        }
    }

    #[test]
    fn a_history_that_came_with_links_keeps_to_its_folder_and_gives_only_what_it_would_have_kept() {
        let dir = tempfile::tempdir().unwrap();
        let project = project(dir.path());
        let elsewhere = dir.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        let theirs = elsewhere.join("theirs");
        fs::write(&theirs, "theirs").unwrap();
        fs::create_dir(&project.history).unwrap();
        for (name, target) in [("objects", &elsewhere), ("working.json", &theirs)] {
            std::os::unix::fs::symlink(target, project.history.join(name)).unwrap();
        }
        let history = History::at(project.history.clone());
        history.opened(&project).unwrap();
        let taken = history.take(&project, Taken::Auto).unwrap().unwrap();
        history.prune(now());
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 1);
        assert_eq!(fs::read_to_string(&theirs).unwrap(), "theirs");

        let mut version = history.read(taken).unwrap();
        let hash = version.files["main.tex"].clone();
        for path in ["../up.tex", "/top.tex", ".hidden/a.tex"] {
            version.files.insert(path.into(), hash.clone());
        }
        let theirs = theirs.to_string_lossy().into_owned();
        version.files.insert("theirs.tex".into(), theirs);
        history.write(taken, &version).unwrap();
        let files = |chosen: &str| history.files(&taken.to_string(), |path| chosen.contains(path));
        let given = files("main.tex ../up.tex /top.tex .hidden/a.tex").unwrap();
        assert_eq!(given, [("main.tex".to_owned(), b"main.tex".to_vec())]);
        assert!(files("theirs.tex").is_err());
    }

    #[test]
    fn a_write_noted_after_the_record_was_lost_leaves_the_other_files_unchanged_from_outside() {
        let dir = tempfile::tempdir().unwrap();
        let project = project(dir.path());
        let root = &project.root;
        let history = History::at(project.history.clone());
        assert!(!history.outside(&project, None).unwrap());
        fs::remove_dir_all(&project.history).unwrap();
        fs::write(root.join("main.tex"), "saved").unwrap();
        history.note(&project, &["main.tex".into()]).unwrap();
        assert!(!history.outside(&project, None).unwrap());
        fs::write(root.join("ch.tex"), "from outside").unwrap();
        assert!(history.outside(&project, Some(&["ch.tex".into()])).unwrap());
    }
}
