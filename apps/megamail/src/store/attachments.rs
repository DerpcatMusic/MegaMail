//! Files going out through, and coming in from, `megamail mcp`.
//!
//! Outgoing mail carries attachments as paths ([`OutgoingMessage::attachments`]) that
//! the worker reads when it builds the message. A review draft can wait for days, so
//! its files are copied into a private store first: what the user reviews is what the
//! agent attached, even after the agent's temporary files are gone.
//!
//! [`OutgoingMessage::attachments`]: megamail_core::worker::OutgoingMessage::attachments

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use megamail_core::config;
use megamail_core::models::{Attachment, human_size, safe_file_name};
use megamail_core::worker::{OutgoingFile, attachment_mime};
use serde_json::{Value, json};

/// Gmail's limit for the files on one message, and the largest that common providers
/// accept once base64 has added a third.
pub const MAX_TOTAL_BYTES: u64 = 25 * 1024 * 1024;
const STORE_DIR: &str = "draft-attachments";
/// Stored files no review draft or campaign refers to are deleted after this long. The
/// delay covers a composer that is still open or a send that is still being retried.
const KEEP_UNREFERENCED: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// A checked file that will be attached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachedFile {
    pub path: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
}

impl AttachedFile {
    fn inspect(path: &str) -> Result<Self, String> {
        let file = OutgoingFile::open(path)?;
        if file.name.chars().any(char::is_control) {
            return Err(format!(
                "attachment {path:?} has control characters in its filename; rename it first"
            ));
        }
        Ok(Self {
            path: path.to_owned(),
            name: file.name,
            mime: file.mime,
            size: file.size,
        })
    }

    pub fn to_json(&self) -> Value {
        json!({ "filename": self.name, "content_type": self.mime, "size_bytes": self.size })
    }
}

/// The `attachments` argument: `None` when it was not given, which for an existing
/// draft means "leave its files alone", unlike an empty list.
pub fn from_args(args: &Value) -> Result<Option<Vec<AttachedFile>>, String> {
    let list = match args.get("attachments") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Array(list)) => list,
        Some(_) => return Err("attachments must be a list of absolute file paths".into()),
    };
    let mut files: Vec<AttachedFile> = Vec::with_capacity(list.len());
    for item in list {
        let raw = item
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or("attachments must be a list of absolute file paths")?;
        let path = match raw.strip_prefix("~/") {
            Some(rest) => dirs::home_dir()
                .ok_or("cannot resolve ~ in an attachment path")?
                .join(rest),
            None => PathBuf::from(raw),
        };
        if !path.is_absolute() {
            return Err(format!(
                "attachment path {raw:?} is relative; pass an absolute path"
            ));
        }
        let file = AttachedFile::inspect(&path.to_string_lossy())?;
        if files.iter().any(|f| f.path == file.path) {
            return Err(format!("attachment {raw:?} is listed twice"));
        }
        files.push(file);
    }
    check_total(&files)?;
    Ok(Some(files))
}

pub fn check_total(files: &[AttachedFile]) -> Result<(), String> {
    let total = files
        .iter()
        .try_fold(0u64, |acc, f| acc.checked_add(f.size))
        .unwrap_or(u64::MAX);
    check_total_bytes(total)
}

pub fn check_total_bytes(total: u64) -> Result<(), String> {
    if total > MAX_TOTAL_BYTES {
        return Err(format!(
            "attachments total {}, over the {} limit for one message; nothing was sent or saved",
            human_size(total),
            human_size(MAX_TOTAL_BYTES)
        ));
    }
    Ok(())
}

/// Pre-check combined size of caller-provided files and received attachments in memory
/// before writing anything to private storage.
pub fn check_combined_received(
    files: &[AttachedFile],
    received: &[Attachment],
) -> Result<(), String> {
    let files_bytes = files
        .iter()
        .try_fold(0u64, |acc, f| acc.checked_add(f.size))
        .unwrap_or(u64::MAX);
    let received_bytes = received
        .iter()
        .try_fold(0u64, |acc, a| acc.checked_add(a.data.len() as u64))
        .unwrap_or(u64::MAX);
    check_total_bytes(files_bytes.saturating_add(received_bytes))
}

pub fn paths(files: &[AttachedFile]) -> Vec<String> {
    files.iter().map(|f| f.path.clone()).collect()
}

pub fn list_json(files: &[AttachedFile]) -> Vec<Value> {
    files.iter().map(AttachedFile::to_json).collect()
}

/// Private copies of the files on one message, in a directory named after its ID.
///
/// Dropping it deletes the copies, so an error on any later step leaves nothing behind.
/// Call [`StoredFiles::keep`] once something durable refers to them.
#[derive(Debug)]
pub struct StoredFiles {
    dir: PathBuf,
    pub files: Vec<AttachedFile>,
    keep: bool,
}

impl StoredFiles {
    /// An empty set for message `id`, under the user's private data directory.
    pub fn new(id: &str) -> Result<Self, String> {
        let root = config::data_base()
            .ok_or("Private attachment storage unavailable")?
            .join(STORE_DIR);
        if let Some(config) = config::config_base() {
            sweep(
                &root,
                &[
                    config.join("agent-drafts.json"),
                    config.join("campaign.jsonl"),
                ],
                KEEP_UNREFERENCED,
            );
        }
        // Draft IDs count per process, and two servers can stage in the same second.
        Ok(Self::at(&root, &format!("{id}-{}", std::process::id())))
    }

    fn at(root: &Path, id: &str) -> Self {
        Self {
            dir: root.join(id),
            files: Vec::new(),
            keep: false,
        }
    }

    /// Copy files the caller named with non-blocking regular-file re-verification and
    /// bounded reads so a swapped FIFO or grown file cannot hang or exceed the cap.
    pub fn add_files(&mut self, files: &[AttachedFile]) -> Result<(), String> {
        let mut used = self
            .files
            .iter()
            .try_fold(0u64, |acc, f| acc.checked_add(f.size))
            .unwrap_or(u64::MAX);
        for file in files {
            let remaining = MAX_TOTAL_BYTES.saturating_sub(used);
            let opened = OutgoingFile::open(&file.path)?;
            if opened.size > remaining {
                return check_total_bytes(used.saturating_add(opened.size));
            }
            let src_path = file.path.clone();
            let copied = self.add_with_io(&file.name, |out| {
                opened.copy_bounded(out, remaining, &src_path)
            })?;
            used = used.saturating_add(copied);
        }
        check_total(&self.files)
    }

    /// Write out files taken from a received message after verifying the total size in memory.
    pub fn add_received(&mut self, items: &[Attachment]) -> Result<(), String> {
        check_combined_received(&self.files, items)?;
        for item in items {
            self.add(&item.safe_file_name(), |out| out.write_all(&item.data))?;
        }
        check_total(&self.files)
    }

    fn add_with_io<T>(
        &mut self,
        name: &str,
        write: impl FnOnce(&mut File) -> Result<T, String>,
    ) -> Result<T, String> {
        let dir = self.dir.join(self.files.len().to_string());
        let fail = |e: io::Error| format!("could not store the attachment {name}: {e}");
        private_dir(&dir).map_err(fail)?;
        let path = dir.join(name);
        let mut out = create_private(&path).map_err(fail)?;
        let result = write(&mut out)?;
        out.sync_all().map_err(fail)?;
        self.files
            .push(AttachedFile::inspect(&path.to_string_lossy())?);
        Ok(result)
    }

    fn add(
        &mut self,
        name: &str,
        write: impl FnOnce(&mut File) -> io::Result<()>,
    ) -> Result<(), String> {
        // One directory per file: two files may share a name, and the recipient
        // sees the name on disk.
        let dir = self.dir.join(self.files.len().to_string());
        let fail = |e: io::Error| format!("could not store the attachment {name}: {e}");
        private_dir(&dir).map_err(fail)?;
        let path = dir.join(name);
        let mut out = create_private(&path).map_err(fail)?;
        write(&mut out)
            .and_then(|()| out.sync_all())
            .map_err(fail)?;
        self.files
            .push(AttachedFile::inspect(&path.to_string_lossy())?);
        Ok(())
    }

    pub fn paths(&self) -> Vec<String> {
        paths(&self.files)
    }

    pub fn keep(mut self) {
        self.keep = true;
    }
}

impl Drop for StoredFiles {
    fn drop(&mut self) {
        if !self.keep
            && let Err(e) = fs::remove_dir_all(&self.dir)
            && e.kind() != ErrorKind::NotFound
        {
            tracing::warn!("could not remove stored attachments: {e}");
        }
    }
}

fn private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

/// Create a file only the user can read. Never opens an existing file or follows a
/// symlink left at `path`.
fn create_private(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// Delete stored files older than `keep` whose ID appears in none of `referrers`.
/// A referrer that cannot be read may refer to anything, so nothing is deleted then.
fn sweep(root: &Path, referrers: &[PathBuf], keep: Duration) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let now = SystemTime::now();
    let old: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| {
            e.metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| now.duration_since(t).is_ok_and(|age| age >= keep))
        })
        .map(|e| e.path())
        .collect();
    if old.is_empty() {
        return;
    }
    let mut referring = String::new();
    for path in referrers {
        match fs::read_to_string(path) {
            Ok(text) => referring.push_str(&text),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => {
                tracing::warn!("kept stored attachments: {}: {e}", path.display());
                return;
            }
        }
    }
    for dir in old {
        let id = dir.file_name().unwrap_or_default().to_string_lossy();
        let posix_needle = format!("{STORE_DIR}/{id}/");
        let win_needle = format!("{STORE_DIR}\\\\{id}\\\\");
        if !referring.contains(&posix_needle)
            && !referring.contains(&win_needle)
            && let Err(e) = fs::remove_dir_all(&dir)
        {
            tracing::warn!("could not remove stored attachments: {e}");
        }
    }
}

/// What a received attachment is, without its bytes. `index` selects it for download.
pub fn received_json(index: usize, item: &Attachment) -> Value {
    json!({
        "index": index,
        "filename": item.name,
        "content_type": received_mime(item),
        "size_bytes": item.data.len(),
        "inline": item.inline,
        "content_id": item.content_id,
    })
}

fn received_mime(item: &Attachment) -> String {
    if item.mime.is_empty() {
        attachment_mime(&item.name, &item.data[..item.data.len().min(4096)])
    } else {
        item.mime.clone()
    }
}

/// Save received attachments into `dir`, numbering names that are already taken.
/// On failure the files this call created are removed again.
pub fn save_received(dir: &Path, items: &[(usize, &Attachment)]) -> Result<Vec<Value>, String> {
    fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    let dir = dir
        .canonicalize()
        .map_err(|e| format!("could not open {}: {e}", dir.display()))?;
    let mut written: Vec<PathBuf> = Vec::new();
    let mut saved = Vec::new();
    for &(index, item) in items {
        let result = create_unused(&dir, &item.safe_file_name()).and_then(|(path, mut file)| {
            written.push(path.clone());
            file.write_all(&item.data)?;
            Ok(path)
        });
        match result {
            Ok(path) => {
                let mut value = received_json(index, item);
                value["path"] = json!(path);
                saved.push(value);
            }
            Err(e) => {
                for path in &written {
                    let _ = fs::remove_file(path);
                }
                return Err(format!(
                    "could not save the attachment {:?} in {}: {e}; no files were kept",
                    item.name,
                    dir.display()
                ));
            }
        }
    }
    Ok(saved)
}

fn create_unused(dir: &Path, name: &str) -> io::Result<(PathBuf, File)> {
    let (stem, ext) = match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    };
    for n in 1..1000 {
        let path = if n == 1 {
            dir.join(name)
        } else {
            dir.join(format!("{stem} ({n}){ext}"))
        };
        match create_private(&path) {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        ErrorKind::AlreadyExists,
        "too many files with this name",
    ))
}

/// The folder for downloads when the caller names none.
pub fn download_dir(args: &Value) -> Result<PathBuf, String> {
    let Some(raw) = args
        .get("destination")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return dirs::download_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
            .ok_or_else(|| "no Downloads folder; pass destination".into());
    };
    let dir = match raw.strip_prefix("~/") {
        Some(rest) => dirs::home_dir().ok_or("cannot resolve ~")?.join(rest),
        None => PathBuf::from(raw),
    };
    if !dir.is_absolute() {
        return Err("destination must be an absolute folder path".into());
    }
    Ok(dir)
}

/// The attachments chosen by the `indexes` argument, or all of them.
pub fn select<'a>(
    args: &Value,
    items: &'a [Attachment],
) -> Result<Vec<(usize, &'a Attachment)>, String> {
    let wanted = match args.get("indexes") {
        None | Some(Value::Null) => return Ok(items.iter().enumerate().collect()),
        Some(Value::Array(list)) if !list.is_empty() => list,
        Some(_) => return Err("indexes must be a non-empty list of attachment indexes".into()),
    };
    let mut out: Vec<(usize, &Attachment)> = Vec::new();
    for value in wanted {
        let index = value.as_u64().and_then(|n| usize::try_from(n).ok());
        let (index, item) = index
            .and_then(|i| items.get(i).map(|item| (i, item)))
            .ok_or_else(|| {
                format!(
                    "no attachment with index {value}; this message has {}",
                    items.len()
                )
            })?;
        if !out.iter().any(|(i, _)| *i == index) {
            out.push((index, item));
        }
    }
    Ok(out)
}

/// The files on a review draft, with those that have since disappeared marked.
pub fn draft_json(paths: &[String]) -> Vec<Value> {
    paths
        .iter()
        .map(|path| match AttachedFile::inspect(path) {
            Ok(file) => file.to_json(),
            Err(error) => json!({
                "filename": Path::new(path).file_name().map(|n| safe_file_name(&n.to_string_lossy())),
                "error": error,
            }),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);

    impl Dir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("megamail-attachments-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn file(&self, name: &str, data: &[u8]) -> String {
            let path = self.0.join(name);
            fs::write(&path, data).unwrap();
            path.to_string_lossy().into_owned()
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn received(name: &str, data: &[u8]) -> Attachment {
        Attachment {
            name: name.into(),
            data: data.to_vec(),
            ..Default::default()
        }
    }

    #[test]
    fn arguments_accept_readable_files_and_reject_everything_else() {
        let dir = Dir::new("args");
        let csv = dir.file("report.csv", b"a,b\n1,2\n");
        let files = from_args(&json!({ "attachments": [csv] }))
            .unwrap()
            .unwrap();
        assert_eq!(
            files[0].to_json(),
            json!({ "filename": "report.csv", "content_type": "text/csv", "size_bytes": 8 })
        );
        assert_eq!(from_args(&json!({})).unwrap(), None);
        assert_eq!(
            from_args(&json!({ "attachments": [] })).unwrap(),
            Some(vec![])
        );

        let missing = dir.0.join("missing.pdf").to_string_lossy().into_owned();
        let folder = dir.0.to_string_lossy().into_owned();
        for (value, expected) in [
            (json!([missing]), "missing.pdf"),
            (json!([folder]), "not a regular file"),
            (json!(["report.csv"]), "absolute path"),
            (json!([csv, csv]), "listed twice"),
            (json!(csv), "list of absolute"),
            (json!([{ "path": csv }]), "list of absolute"),
            (json!([""]), "list of absolute"),
        ] {
            let error = from_args(&json!({ "attachments": value })).unwrap_err();
            assert!(error.contains(expected), "{value}: {error}");
        }
    }

    #[test]
    fn oversized_files_are_refused_before_they_are_read() {
        let dir = Dir::new("size");
        let path = dir.file("big.bin", b"");
        // Sparse, so the test writes nothing.
        let file = OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len(MAX_TOTAL_BYTES).unwrap();
        assert!(from_args(&json!({ "attachments": [path] })).is_ok());
        file.set_len(MAX_TOTAL_BYTES + 1).unwrap();
        let error = from_args(&json!({ "attachments": [path] })).unwrap_err();
        assert!(error.contains("limit"), "{error}");
    }

    #[test]
    fn stored_copies_outlive_their_source_and_are_removed_unless_kept() {
        let dir = Dir::new("store");
        fs::create_dir(dir.0.join("sub")).unwrap();
        let one = dir.file("same.txt", b"one");
        let two = dir.file("sub/same.txt", b"two");
        let files = from_args(&json!({ "attachments": [one, two] }))
            .unwrap()
            .unwrap();
        let root = dir.0.join("store");

        let mut stored = StoredFiles::at(&root, "agent-1");
        stored.add_files(&files).unwrap();
        fs::remove_file(&one).unwrap();
        fs::remove_file(&two).unwrap();
        let copies = stored.paths();
        assert!(copies.iter().all(|p| p.ends_with("/same.txt")));
        assert_eq!(fs::read(&copies[0]).unwrap(), b"one");
        assert_eq!(fs::read(&copies[1]).unwrap(), b"two");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(Path::new(&copies[0])), 0o600);
            assert_eq!(mode(&root.join("agent-1")), 0o700);
        }
        stored.keep();
        assert!(Path::new(&copies[0]).exists());

        let mut dropped = StoredFiles::at(&root, "agent-2");
        dropped.add_received(&[received("x.txt", b"x")]).unwrap();
        drop(dropped);
        assert!(!root.join("agent-2").exists());
    }

    #[test]
    fn sweep_deletes_only_old_unreferenced_files() {
        let dir = Dir::new("sweep");
        let root = dir.0.join(STORE_DIR);
        for id in ["agent-1", "agent-10"] {
            let mut stored = StoredFiles::at(&root, id);
            stored.add_received(&[received("x.txt", b"x")]).unwrap();
            stored.keep();
        }
        let queue = PathBuf::from(dir.file(
            "queue.json",
            root.join("agent-10/0/x.txt").to_string_lossy().as_bytes(),
        ));
        let absent = dir.0.join("absent.jsonl");
        sweep(&root, &[queue.clone(), absent.clone()], KEEP_UNREFERENCED);
        assert!(root.join("agent-1").exists(), "too young to delete");
        // A folder cannot be read as a file: the referrers are unknown.
        sweep(&root, &[queue.clone(), dir.0.clone()], Duration::ZERO);
        assert!(root.join("agent-1").exists(), "referrers unreadable");
        sweep(&root, &[queue, absent], Duration::ZERO);
        assert!(!root.join("agent-1").exists());
        assert!(root.join("agent-10").exists(), "still referenced");
    }

    #[test]
    fn downloads_stay_in_the_folder_and_never_overwrite() {
        let dir = Dir::new("download");
        let target = dir.0.join("in");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("report.pdf"), b"mine").unwrap();
        let outside = dir.0.join("outside.txt");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, target.join("link.txt")).unwrap();
        let items = [
            received("report.pdf", b"one"),
            received("../../escape.txt", b"two"),
            received("/etc/passwd", b"three"),
            received(".bashrc", b"four"),
            received("link.txt", b"five"),
            received("..", b"six"),
        ];
        let saved = save_received(&target, &select(&json!({}), &items).unwrap()).unwrap();
        let names: Vec<String> = saved
            .iter()
            .map(|v| {
                let path = PathBuf::from(v["path"].as_str().unwrap());
                assert_eq!(path.parent(), Some(&*target.canonicalize().unwrap()));
                path.file_name().unwrap().to_string_lossy().into_owned()
            })
            .collect();
        assert_eq!(
            names,
            [
                "report (2).pdf",
                "escape.txt",
                "passwd",
                "bashrc",
                "link (2).txt",
                "attachment"
            ]
        );
        assert_eq!(fs::read(target.join("report.pdf")).unwrap(), b"mine");
        assert!(!outside.exists() && !dir.0.join("escape.txt").exists());
    }

    #[test]
    fn indexes_select_attachments_and_unknown_ones_fail() {
        let items = [received("a", b"a"), received("b", b"b")];
        let picked = select(&json!({ "indexes": [1, 1] }), &items).unwrap();
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].1.name, "b");
        for bad in [json!([2]), json!([-1]), json!(["0"]), json!([]), json!(0)] {
            assert!(select(&json!({ "indexes": bad }), &items).is_err(), "{bad}");
        }
    }

    #[test]
    fn check_total_saturates_on_u64_overflow_and_prechecks_received_before_writing() {
        let huge = [
            AttachedFile {
                path: "/a".into(),
                name: "a".into(),
                mime: "application/octet-stream".into(),
                size: u64::MAX - 5,
            },
            AttachedFile {
                path: "/b".into(),
                name: "b".into(),
                mime: "application/octet-stream".into(),
                size: 10,
            },
        ];
        assert!(check_total(&huge).is_err());

        let dir = Dir::new("precheck");
        let mut stored = StoredFiles::at(&dir.0, "oversize");
        let big = received("big.bin", &vec![0u8; (MAX_TOTAL_BYTES as usize) + 1]);
        assert!(stored.add_received(&[big]).is_err());
        assert!(
            !dir.0.join("oversize").exists(),
            "oversized received attachments must fail before writing to disk"
        );
    }
}
