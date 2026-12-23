//! The command line's paths for a window: windowsMainService.ts `open` with the CLI's `--diff`, `--merge`, `--add`, `--remove`,
//! `--goto` and `--wait`, and window.ts `onOpenFiles` and `trackClosedWaitFiles` for the editors they open.

use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use futures::FutureExt as _;
use futures::channel::oneshot;
use gpui::{Context, Window};
use serde_json::{Value, json};

use super::Workbench;
use super::workspace_actions::Openable;
use crate::argv::{ParsedArgs, parse_line_and_column_aware};
use crate::commands::Outcome;
use crate::editor::uri_value;
use crate::launch::Answer;

/// `IPathToOpen` of a file: its `--goto` line and column become the editor's selection.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FileToOpen {
    pub path: PathBuf,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

/// `IFilesToOpen`: the files to open, to diff (2) or to merge (4, the result last), and `--wait`.
#[derive(Clone, Default)]
pub(crate) struct FilesToOpen {
    pub open: Vec<FileToOpen>,
    pub diff: Vec<PathBuf>,
    pub merge: Vec<PathBuf>,
    pub wait: Option<Wait>,
}

impl FilesToOpen {
    pub fn is_empty(&self) -> bool {
        self.open.is_empty() && self.diff.is_empty() && self.merge.is_empty()
    }

    /// Ends the `--wait` of files no workbench took.
    pub fn refuse_wait(&mut self) {
        if let Some(wait) = self.wait.take() {
            wait.refuse();
        }
    }

    /// `filesToWait.paths`: the diffed files, the merge result and the opened files.
    fn paths_to_wait_for(&self) -> Vec<PathBuf> {
        let merge_result = self.merge.get(3).cloned();
        self.diff.iter().cloned().chain(merge_result).chain(self.open.iter().map(|file| file.path.clone())).collect()
    }
}

/// Port decision: tells the waiting CLI that nothing opened, where a deleted marker says that the wait completed. The CLI
/// deletes its marker itself (cli.rs `wait_until_deleted`). Only an empty regular file, as the CLI makes it, is written.
pub(crate) fn write_refusal(marker: &Path) {
    let is_marker = |metadata: std::fs::Metadata| metadata.is_file() && metadata.len() == 0;
    // Before the open, which waits on a named pipe.
    if !std::fs::symlink_metadata(marker).is_ok_and(is_marker) {
        return;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true);
    // A link that took the marker's place meanwhile is not followed.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW);
    // FILE_FLAG_OPEN_REPARSE_POINT.
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, 0x0020_0000);
    let Ok(mut file) = options.open(marker) else { return };
    if file.metadata().is_ok_and(is_marker) {
        let _ = file.write_all(b"refused");
    }
}

static REFUSALS: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

/// Whether the `--wait` this process was started with was refused.
static OWN_WAIT_REFUSED: AtomicBool = AtomicBool::new(false);

/// Runs `write` on `thread`, as the marker may be on a share that does not answer; here when no thread starts.
fn write_on(thread: std::thread::Builder, write: impl Fn() + Send + Sync + 'static) {
    let write = Arc::new(write);
    let on_thread = write.clone();
    match thread.spawn(move || on_thread()) {
        Ok(refusal) => {
            let mut refusals = REFUSALS.lock().unwrap();
            refusals.retain(|refusal| !refusal.is_finished());
            refusals.push(refusal);
        }
        Err(_) => write(),
    }
}

/// Before the process exits: until every refusal is written, 5 s at most.
pub(crate) fn wait_for_refusals() {
    wait_for_refusals_with(|| {});
}

/// The end of `main`. A refusal the marker could not take reaches the CLI as this process's exit code (cli.rs
/// `wait_until_deleted`), which would else read as a completed wait.
pub(crate) fn finish_refusals() -> anyhow::Result<()> {
    wait_for_refusals();
    anyhow::ensure!(!OWN_WAIT_REFUSED.load(Ordering::SeqCst), "the files to wait for did not open");
    Ok(())
}

fn wait_for_refusals_with(mut unfinished: impl FnMut()) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while REFUSALS.lock().unwrap().iter().any(|refusal| !refusal.is_finished()) && Instant::now() < deadline {
        unfinished();
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// `--wait` of a command line: its marker file (none on a UNC host that is not allowed) and, from a second instance, the
/// connection that is told how the wait ended.
#[derive(Clone, Default)]
pub(crate) struct Wait {
    pub marker: Option<PathBuf>,
    pub launch: Option<Answer>,
    /// Of the command line this process was started with.
    pub own: bool,
}

impl Wait {
    /// The marker as given, on whatever host.
    pub fn marker_path(args: &ParsedArgs) -> Option<PathBuf> {
        args.string("waitMarkerFilePath").filter(|_| args.flag("wait")).map(PathBuf::from)
    }

    pub fn from_args(args: &ParsedArgs) -> Option<Wait> {
        let marker = Self::marker_path(args)?;
        // Changing or deleting the marker would reach its host.
        let allowed = files::unc::check_unc_access(&marker).inspect_err(|error| eprintln!("[windows] Invalid path provided: {}, {error}", marker.display())).is_ok();
        Some(Wait { marker: allowed.then_some(marker), ..Wait::default() })
    }

    pub fn complete(self) {
        if let Some(marker) = self.marker {
            let _ = std::fs::remove_file(marker);
        }
        if let Some(launch) = self.launch {
            launch.completed();
        }
    }

    /// No workbench took the files. A second instance marks its marker itself.
    pub fn refuse(self) {
        if self.own {
            OWN_WAIT_REFUSED.store(true, Ordering::SeqCst);
        }
        match (self.launch, self.marker) {
            (Some(launch), _) => launch.refused(),
            (None, Some(marker)) => write_on(std::thread::Builder::new().name("refuse-wait".into()), move || write_refusal(&marker)),
            (None, None) => {}
        }
    }
}

/// The command line's paths sorted as windowsMainService.ts `open` sorts them: folders and workspaces to open (or to
/// add to the last active window with `--add`) and files.
#[derive(Default)]
pub(crate) struct CommandLine {
    pub workspaces: Vec<PathBuf>,
    /// `--folder-uri`: `cliArgToUri` of each.
    pub folder_uris: Vec<crate::uri::Uri>,
    pub folders_to_add: Vec<PathBuf>,
    /// `--remove`: the folders to remove from the last active window.
    pub folders_to_remove: Vec<PathBuf>,
    /// `--remove --folder-uri`: the folders of other schemes to remove from the last active window.
    pub folder_uris_to_remove: Vec<crate::uri::Uri>,
    pub files: FilesToOpen,
    pub new_window: bool,
    pub reuse_window: bool,
}

impl CommandLine {
    /// windowsMainService.ts `open`: `--add` and `--remove` need a window to add to or remove from (none on the first
    /// start, or after the last one closed); without one the folders open as workspaces.
    pub fn without_window(&mut self) {
        let added = std::mem::take(&mut self.folders_to_add);
        self.workspaces.extend(added);
        let removed = std::mem::take(&mut self.folders_to_remove);
        self.workspaces.extend(removed);
        let removed = std::mem::take(&mut self.folder_uris_to_remove);
        self.folder_uris.extend(removed);
    }

    /// Drops the folders to add or remove; true when there were any.
    pub fn take_folder_edits(&mut self) -> bool {
        let added = std::mem::take(&mut self.folders_to_add);
        let removed = std::mem::take(&mut self.folders_to_remove);
        let removed_uris = std::mem::take(&mut self.folder_uris_to_remove);
        !(added.is_empty() && removed.is_empty() && removed_uris.is_empty())
    }

    /// The paths relative to `cwd`; with `--goto` each one's `:line:column` is cut off first. A path that does not
    /// exist is a file to create (`ignoreFileNotFound`).
    pub fn from_args(args: &ParsedArgs, cwd: &Path) -> CommandLine {
        let mut command_line = CommandLine { new_window: args.flag("new-window"), reuse_window: args.flag("reuse-window"), ..CommandLine::default() };
        let mut files = Vec::new();
        for arg in &args.positional {
            let (path, line, column) = match args.flag("goto") {
                true => match parse_line_and_column_aware(arg) {
                    Ok(parsed) => parsed,
                    Err(error) => {
                        eprintln!("[windows] {error}");
                        continue;
                    }
                },
                false => (arg.clone(), None, None),
            };
            let path = sanitize_file_path(Path::new(&path), cwd);
            if let Err(error) = files::unc::check_unc_access(&path) {
                eprintln!("[windows] Invalid path provided: {}, {error}", path.display());
                continue;
            }
            let openable = if path.exists() { Openable::of(path) } else { Openable::File(path) };
            match openable {
                Openable::Workspace(path) if args.flag("add") && path.is_dir() => command_line.folders_to_add.push(path),
                Openable::Workspace(path) if args.flag("remove") && path.is_dir() => command_line.folders_to_remove.push(path),
                Openable::Workspace(path) => command_line.workspaces.push(path),
                Openable::File(path) => files.push(FileToOpen { path, line, column }),
            }
        }
        if args.flag("diff") && files.len() >= 2 {
            command_line.files.diff = files.drain(..).take(2).map(|file| file.path).collect();
        } else if args.flag("merge") && files.len() == 4 {
            command_line.files.merge = files.drain(..).map(|file| file.path).collect();
        }
        command_line.files.open = files;
        for raw in args.strings("folder-uri") {
            match crate::uri::Uri::parse(raw) {
                Ok(mut uri) if !uri.scheme.is_empty() => {
                    if uri.path.is_empty() {
                        uri.path = "/".into();
                    }
                    match args.flag("remove") {
                        true => command_line.folder_uris_to_remove.push(uri),
                        false => command_line.folder_uris.push(uri),
                    }
                }
                _ => eprintln!("[windows] Invalid URI input string, scheme missing: {raw}"),
            }
        }
        command_line.files.wait = Wait::from_args(args);
        command_line
    }
}

/// The user data folder whose backups and workspace storage `sanitize_file_path` moves; main.rs sets it.
pub(crate) static USER_DATA: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// path.ts `normalize`: `.` and `..` resolved without the disk; a `..` above the root stays at the root.
pub(crate) fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir if matches!(normalized.components().next_back(), Some(Component::Normal(_))) => drop(normalized.pop()),
            Component::ParentDir if normalized.has_root() => {}
            component => normalized.push(component),
        }
    }
    normalized
}

/// extpath.ts `sanitizeFilePath`: `candidate` made absolute against `cwd`, normalized (`.` dropped, `..` resolved) and
/// without trailing separators but the root's. A drive letter alone is its root on Windows. Elsewhere a leading `//`
/// is one `/` (`posix.normalize`), except while a test emulates Windows' UNC checks, for which it is a UNC root as
/// Windows keeps `\\host\share`.
pub(crate) fn sanitize_file_path(candidate: &Path, cwd: &Path) -> PathBuf {
    // `isAbsolute`: on Windows a root without a drive (`\folder`) is absolute too.
    let joined = match candidate.has_root() {
        true => candidate.to_path_buf(),
        false => cwd.join(candidate),
    };
    let mut sanitized = normalize_path(&joined);
    if cfg!(windows) && sanitized.as_os_str().to_string_lossy().ends_with(':') {
        sanitized.push(std::path::MAIN_SEPARATOR_STR);
    }
    let bytes = joined.as_os_str().as_encoded_bytes();
    let sanitized = match cfg!(not(windows)) && bytes.starts_with(b"//") && !bytes.starts_with(b"///") && files::unc::is_unc_access_restricted() {
        true => [std::ffi::OsStr::new("/"), sanitized.as_os_str()].into_iter().collect::<std::ffi::OsString>().into(),
        false => sanitized,
    };
    // `Path` equality ignores a trailing `.` or `/`; the id hashes the bytes.
    if joined.as_os_str() != sanitized.as_os_str()
        && let Some(user_data) = USER_DATA.get()
    {
        move_workspace_data(user_data, &joined, &sanitized);
    }
    sanitized
}

/// Until paths were sanitized on open and restore, a window kept its path as given (`code .` stored `<cwd>/.`) and its
/// workspace id hashed those bytes: its backups and workspace storage move to the sanitized path's id, unless that id
/// has its own.
fn move_workspace_data(user_data: &Path, given: &Path, sanitized: &Path) {
    let id = |path: &Path| exthost::session::workspace_id(&config::workspace::Workspace::unread(path.to_path_buf()));
    let (old, new) = (id(given), id(sanitized));
    for home in [user_data.join("Backups"), user_data.join("User/workspaceStorage")] {
        let (from, to) = (home.join(&old), home.join(&new));
        // `symlink_metadata`: a dangling link at `to` is data too.
        if from.is_dir()
            && to.symlink_metadata().is_err()
            && let Err(error) = std::fs::rename(&from, &to)
        {
            eprintln!("[workspaces] moving {} to {}: {error}", from.display(), to.display());
        }
    }
}

/// windowsMainService.ts `doResolveFilePath`: `sanitizeFilePath(normalize(path), cwd())`, as every path is taken that
/// opens a window or a file.
pub(crate) fn sanitized(path: &Path) -> PathBuf {
    sanitize_file_path(path, &std::env::current_dir().unwrap_or_default())
}

/// A `--wait` until its editors opened or failed to, or its window went away.
pub(crate) struct OpeningWait {
    wait: std::cell::Cell<Option<Wait>>,
    opened: std::cell::Cell<bool>,
    /// Paths whose editor closed before the open settled, as a custom editor shows its tab while it resolves.
    closed: std::cell::RefCell<Vec<PathBuf>>,
    /// Paths that did not open.
    failed: std::cell::RefCell<Vec<PathBuf>>,
    /// The paths of each open without an answer yet.
    pending: std::cell::RefCell<Vec<(Vec<PathBuf>, oneshot::Receiver<Result<Value, Value>>)>>,
}

impl OpeningWait {
    fn new(wait: Wait, opens: Vec<(Vec<PathBuf>, Outcome)>) -> Self {
        let opening = Self { wait: std::cell::Cell::new(Some(wait)), opened: Default::default(), closed: Default::default(), failed: Default::default(), pending: Default::default() };
        for (paths, outcome) in opens {
            match outcome {
                Outcome::Ready(result) => opening.settled(paths, result.is_ok()),
                Outcome::Pending(receiver) => opening.pending.borrow_mut().push((paths, receiver)),
            }
        }
        opening.take_answers();
        opening
    }

    fn settled(&self, paths: Vec<PathBuf>, opened: bool) {
        match opened {
            true => self.opened.set(true),
            false => self.failed.borrow_mut().extend(paths),
        }
    }

    /// Until every open settled. One that stays pending does not hide that another opened.
    async fn settle(&self) {
        std::future::poll_fn(|cx| {
            self.settle_answered(|receiver| receiver.poll_unpin(cx).map(|answer| matches!(answer, Ok(Ok(_)))));
            match self.pending.borrow().is_empty() {
                true => Poll::Ready(()),
                false => Poll::Pending,
            }
        })
        .await;
    }

    /// The answers that came before `settle` ran again.
    fn take_answers(&self) {
        self.settle_answered(|receiver| match receiver.try_recv() {
            Ok(None) => Poll::Pending,
            answer => Poll::Ready(matches!(answer, Ok(Some(Ok(_))))),
        });
    }

    fn settle_answered(&self, mut opened: impl FnMut(&mut oneshot::Receiver<Result<Value, Value>>) -> Poll<bool>) {
        self.pending.borrow_mut().retain_mut(|(paths, receiver)| match opened(receiver) {
            Poll::Ready(opened) => {
                self.settled(std::mem::take(paths), opened);
                false
            }
            Poll::Pending => true,
        });
    }

    /// Complete when a file opened, else refused; nothing once it ended or its files are tracked.
    fn end(&self) {
        match self.wait.take() {
            Some(wait) if self.opened.get() => wait.complete(),
            Some(wait) => wait.refuse(),
            None => {}
        }
    }
}

/// window.ts `trackClosedWaitFiles`: the marker is deleted once every waited path's editors closed and none is dirty.
pub(crate) struct WaitFiles {
    wait: Wait,
    paths: Vec<PathBuf>,
    open: Vec<PathBuf>,
}

/// The path a `--wait` knows `resource` by: a file, or an untitled editor of a file that does not exist yet.
fn waited_path(resource: &Value) -> Option<PathBuf> {
    matches!(resource["scheme"].as_str(), Some("file" | "untitled")).then(|| PathBuf::from(crate::uri::json_fs_path(resource)))
}

impl Workbench {
    /// window.ts `onOpenFiles` and layout.ts `resolveEditorsToOpen`: the merge editor, else the diff editor, else each
    /// file pinned at its `--goto` selection; then `--wait` tracks them. `startup` is the first window's editor resolver
    /// cache and whether its editors are known, for `open_startup_file`.
    pub(crate) fn open_command_line_files(&mut self, files: FilesToOpen, startup: Option<(&[String], bool)>, window: &mut Window, cx: &mut Context<Self>) {
        let file_uri = |path: &Path| uri_value("file", path);
        let mut opens = Vec::new();
        if let [input1, input2, base, result] = &files.merge[..] {
            let input = |path: &PathBuf| json!({ "uri": file_uri(path), "title": path.file_name().map(|name| name.to_string_lossy()), "description": "" });
            let args = json!({ "base": file_uri(base), "input1": input(input1), "input2": input(input2), "output": file_uri(result) });
            opens.push((vec![result.clone()], self.execute_command("_open.mergeEditor", vec![args], window, cx)));
        } else if let [original, modified] = &files.diff[..] {
            let args = vec![file_uri(original), file_uri(modified), Value::Null, json!([null, { "pinned": true }])];
            opens.push((files.diff.clone(), self.execute_command("_workbench.diff", args, window, cx)));
        }
        for file in &files.open {
            // editor.ts `pathsToEditors`: a file that does not exist opens untitled, saved to its path (`forceUntitled`).
            let outcome = if !file.path.exists() {
                self.execute_command("_workbench.open", vec![uri_value("untitled", &file.path), json!([null, { "pinned": true }])], window, cx)
            } else if let Some(line) = file.line {
                let selection = json!({ "startLineNumber": line, "startColumn": file.column.unwrap_or(1) });
                self.execute_command("_workbench.open", vec![file_uri(&file.path), json!([null, { "pinned": true, "selection": selection }])], window, cx)
            } else if let Some((resolver_cache, editors_known)) = startup {
                self.open_startup_file(file.path.clone(), resolver_cache, editors_known, window, cx)
            } else {
                self.open_disk_resource("file", file.path.clone(), true, window, cx)
            };
            opens.push((vec![file.path.clone()], outcome));
        }
        let Some(wait) = files.wait.clone() else { return };
        if files.is_empty() {
            self.waits.push(wait);
            return;
        }
        let paths = files.paths_to_wait_for();
        // Before the task runs: the window may close first. An open custom editor has answered by now.
        let opening = Rc::new(OpeningWait::new(wait, opens));
        self.opening_waits.push(opening.clone());
        cx.spawn_in(window, async move |workbench, cx| {
            opening.settle().await;
            let _ = workbench.update(cx, |workbench, _| {
                workbench.opening_waits.retain(|other| !Rc::ptr_eq(other, &opening));
                if opening.opened.get() && let Some(wait) = opening.wait.take() {
                    let (closed, failed) = (opening.closed.take(), opening.failed.take());
                    let is_shown = |path: &PathBuf| workbench.wait_shown.iter().any(|(_, shown)| shown == path);
                    // A replacement that is still pending counts its own failure (`count_as_closed`).
                    let is_open = |path: &&PathBuf| is_shown(path) || !closed.contains(path) && (!failed.contains(path) || workbench.wait_replacing.contains(path));
                    let open = paths.iter().filter(is_open).cloned().collect();
                    workbench.wait_files.push(WaitFiles { wait, open, paths });
                    workbench.release_closed_wait_files();
                }
            });
            // No editor opened, or the workbench is gone. Port decision: window.ts deletes the marker of a wait whose editors
            // did not open, which reports it as complete.
            opening.end();
        })
        .detach();
    }

    /// editor.ts `whenEditorClosed`, from the state after a change: an editor of a waited path that left its group
    /// closes it, unless the path came into another group (`EditorCloseContext.MOVE`); one that stays shows the
    /// replacing editor (`REPLACE`, an untitled file saved). A diff editor shows both sides and a merge editor its
    /// result (`EditorResourceAccessor.getOriginalUri`).
    pub(super) fn release_closed_wait_files(&mut self) {
        let mut shown = Vec::new();
        for group in self.groups_in_grid_order() {
            for editor in self.editors.group_tabs(group).0 {
                if let Some(diff) = self.editors.diffs.get(&editor.model_id) {
                    shown.extend([(group, diff.original.path.clone()), (group, diff.modified.path.clone())]);
                } else if let Some(merge) = self.editors.merges.get(&editor.model_id) {
                    shown.push((group, merge.result.path.clone()));
                } else if editor.document().scheme == "file" || editor.text_model().associated_file {
                    shown.push((group, editor.document().path.clone()));
                } else if let Some(path) = self.tab_resource(editor).and_then(waited_path) {
                    shown.push((group, path));
                }
            }
        }
        let before = std::mem::replace(&mut self.wait_shown, shown);
        let shown = &self.wait_shown;
        let came_in = |path: &PathBuf| shown.iter().any(|entry| &entry.1 == path && !before.contains(entry));
        let closed: Vec<&PathBuf> = before.iter().filter(|entry| !shown.contains(entry) && !came_in(&entry.1)).map(|(_, path)| path).collect();
        for wait in &mut self.wait_files {
            wait.open.retain(|path| !closed.contains(&path));
        }
        for opening in &self.opening_waits {
            opening.closed.borrow_mut().extend(closed.iter().map(|path| (*path).clone()));
        }
        self.delete_saved_wait_markers();
    }

    /// `EditorCloseContext.REPLACE`: the editor of `resource` that closes next is replaced by another one of it, which may
    /// open later.
    pub(super) fn keep_wait_on_replace(&mut self, resource: &Value) {
        let path = waited_path(resource);
        self.wait_shown.retain(|(_, shown)| Some(shown) != path.as_ref());
    }

    /// After `keep_wait_on_replace`: `opened` as it is, with the close of `resource` counted when its replacement fails to
    /// open and no other open of it is pending. Port decision: upstream shows the error in the editor's place
    /// (editorPanes.ts `doShowError`).
    pub(super) fn end_wait_unless_replaced(&mut self, resource: &Value, opened: Outcome, cx: &mut Context<Self>) -> Outcome {
        let Some(path) = waited_path(resource) else { return opened };
        match opened {
            Outcome::Ready(result) => {
                if result.is_err() {
                    self.count_as_closed(&path);
                }
                Outcome::Ready(result)
            }
            Outcome::Pending(mut opening) => {
                let answered = opening.try_recv().ok().flatten();
                if let Some(Ok(value)) = answered {
                    return Outcome::Ready(Ok(value));
                }
                let (reply, receiver) = futures::channel::oneshot::channel();
                self.wait_replacing.push(path.clone());
                cx.spawn(async move |workbench, cx| {
                    let result = match answered {
                        Some(result) => Ok(result),
                        None => opening.await,
                    };
                    let _ = workbench.update(cx, |workbench, _| {
                        if let Some(index) = workbench.wait_replacing.iter().position(|replacing| *replacing == path) {
                            workbench.wait_replacing.swap_remove(index);
                        }
                        if !matches!(result, Ok(Ok(_))) {
                            workbench.count_as_closed(&path);
                        }
                    });
                    if let Ok(result) = result {
                        let _ = reply.send(result);
                    }
                })
                .detach();
                Outcome::Pending(receiver)
            }
        }
    }

    /// An open of `resource` while a replacement of it is pending: the wait may end only once this one settled too.
    pub(super) fn join_pending_replacement(&mut self, resource: &Value, opened: Outcome, cx: &mut Context<Self>) -> Outcome {
        match waited_path(resource).is_some_and(|path| self.wait_replacing.contains(&path)) {
            true => self.end_wait_unless_replaced(resource, opened, cx),
            false => opened,
        }
    }

    /// Ends the waits on `path` unless an editor shows it or may still open.
    fn count_as_closed(&mut self, path: &Path) {
        if self.wait_shown.iter().any(|(_, shown)| shown == path) || self.wait_replacing.iter().any(|replacing| replacing == path) {
            return;
        }
        for wait in &mut self.wait_files {
            wait.open.retain(|open| open != path);
        }
        for opening in &self.opening_waits {
            opening.closed.borrow_mut().push(path.to_path_buf());
        }
        self.delete_saved_wait_markers();
    }

    /// The resource of a notebook, custom editor or media preview tab.
    fn tab_resource(&self, tab: &crate::editor::OpenEditor) -> Option<&Value> {
        let document = tab.document();
        if document.scheme == crate::notebook::NOTEBOOK_EDITOR_SCHEME {
            return self.host.notebooks.model(&document.path.to_string_lossy()).map(|model| &model.uri);
        }
        self.webview_panel(&document.path).filter(|panel| panel.shows(tab))?.custom.as_ref().map(|custom| &custom.resource)
    }

    /// `whenEditorClosed`: a wait whose editors closed deletes its marker once none of its files is dirty (a pending
    /// auto save), checked each frame as `onDidChangeDirty` would.
    pub(super) fn delete_saved_wait_markers(&mut self) {
        if self.wait_files.is_empty() {
            return;
        }
        // A custom document is no dirty `file`: its working copy has a `vscode-custom-editor` resource.
        let notebook_dirty = |path: &PathBuf| self.host.notebooks.models.iter().any(|model| model.dirty && model.uri["scheme"] == "file" && waited_path(&model.uri).as_ref() == Some(path));
        let dirty = |path: &PathBuf| self.editors.model("file", path).is_some_and(|editor| editor.is_dirty()) || notebook_dirty(path);
        let (done, waiting): (Vec<WaitFiles>, _) = std::mem::take(&mut self.wait_files).into_iter().partition(|wait| wait.open.is_empty() && !wait.paths.iter().any(dirty));
        self.wait_files = waiting;
        for wait in done {
            wait.wait.complete();
        }
    }

    /// windowsMainService.ts `handleWaitMarkerFile`: the window used for `--wait` closed, so every marker it holds is
    /// deleted. A wait whose files are all still opening is refused, as none showed.
    pub(super) fn delete_wait_markers(&mut self) {
        self.take_waits_to_complete().into_iter().for_each(Wait::complete);
    }

    /// Every wait of the window whose marker is to be deleted; the others are refused.
    pub(super) fn take_waits_to_complete(&mut self) -> Vec<Wait> {
        let mut waits = std::mem::take(&mut self.waits);
        waits.extend(std::mem::take(&mut self.wait_files).into_iter().map(|files| files.wait));
        for opening in std::mem::take(&mut self.opening_waits) {
            opening.take_answers();
            match opening.opened.get() {
                true => waits.extend(opening.wait.take()),
                false => opening.end(),
            }
        }
        waits
    }
}

#[cfg(test)]
mod tests;
