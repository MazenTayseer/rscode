use std::path::{Path, PathBuf};

use exthost::scan::scan_extension;
use gpui::{TestAppContext, VisualTestContext};
use serde_json::json;

use super::CommandLine;
use crate::argv;
use crate::host_sync::{HostMessage, HostSync};
use crate::languages::Languages;
use crate::theme::load_theme;
use crate::workbench::Workbench;

fn workbench_in<'a>(name: &str, cx: &'a mut TestAppContext) -> (PathBuf, gpui::Entity<Workbench>, &'a mut VisualTestContext) {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let themes = scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
    let theme = load_theme(&[themes], "Dark Modern").unwrap();
    let dir = std::env::temp_dir().join(format!("code-gpui-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("folder")).unwrap();
    for file in ["a.txt", "b.txt", "c.txt", "d.txt"] {
        std::fs::write(dir.join(file), "one\ntwo\nthree").unwrap();
    }
    let settings = std::sync::Arc::new(std::sync::Mutex::new(config::service::Settings::load(config::registry::Registry::with_extensions(&[]), dir.join("User"), None)));
    // Closing the last window saves the windows state on Linux and Windows (lifecycle.rs `save_windows_state`), which reads AppState.
    cx.update(|cx| {
        let shared_storage = std::sync::Arc::new(std::sync::Mutex::new(storage::Storage::in_memory()));
        cx.set_global(crate::AppState { args: Vec::new(), runtime: exthost::Runtime::Bun, user_data: dir.join("user-data"), app_root: app_root.clone(), builtins: Vec::new(), user_extensions_folder: dir.join("extensions"), shared_storage });
    });
    let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, Languages::new(&[]), settings, HostSync::new(std::sync::mpsc::channel().0), cx));
    (dir, workbench, cx)
}

fn command_line(args: &[&str], cwd: &Path) -> CommandLine {
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    CommandLine::from_args(&argv::parse_and_validate(&args).unwrap().0, cwd)
}

fn wait_marker(command_line: &CommandLine) -> Option<PathBuf> {
    command_line.files.wait.as_ref().unwrap().marker.clone()
}

/// `//var/...` is `/var/...` on macOS and Linux, and a path on UNC host `var` to the check.
#[cfg(unix)]
fn on_unc_host(path: &Path) -> (PathBuf, String) {
    (PathBuf::from(format!("/{}", path.display())), path.components().nth(1).unwrap().as_os_str().to_str().unwrap().to_owned())
}

#[cfg(unix)]
#[test]
fn a_command_line_path_on_a_refused_unc_host_is_left_out() {
    let dir = std::env::temp_dir().join(format!("code-gpui-cli-unc-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), "").unwrap();
    let (unc, host) = on_unc_host(&dir.join("a.txt"));
    files::unc::restrict_unc_access_on_this_thread(Some(&[]));
    assert!(command_line(&[unc.to_str().unwrap()], &dir).files.open.is_empty());
    files::unc::restrict_unc_access_on_this_thread(Some(&[&host]));
    assert_eq!(command_line(&[unc.to_str().unwrap()], &dir).files.open.len(), 1);
    files::unc::restrict_unc_access_on_this_thread(None);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Deleting it would reach the host.
#[cfg(unix)]
#[test]
fn a_wait_marker_on_a_refused_unc_host_is_left_out() {
    let (marker, host) = on_unc_host(Path::new("/tmp/marker"));
    let args = ["--wait", "--waitMarkerFilePath", marker.to_str().unwrap()];
    files::unc::restrict_unc_access_on_this_thread(Some(&[]));
    assert_eq!(wait_marker(&command_line(&args, Path::new("/"))), None);
    files::unc::restrict_unc_access_on_this_thread(Some(&[&host]));
    assert_eq!(wait_marker(&command_line(&args, Path::new("/"))), Some(marker.clone()));
    files::unc::restrict_unc_access_on_this_thread(None);
}

/// The path comes from the command line of another process.
#[cfg(unix)]
#[test]
fn refusing_a_wait_changes_only_an_empty_marker_file() {
    let dir = std::env::temp_dir().join(format!("rscode-refuse-wait-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let [marker, document, link, target, missing] = ["marker", "document", "link", "target", "missing"].map(|name| dir.join(name));
    std::fs::write(&document, "text").unwrap();
    for empty in [&marker, &target] {
        std::fs::write(empty, "").unwrap();
    }
    std::os::unix::fs::symlink(&target, &link).unwrap();
    for path in [&marker, &document, &link, &missing] {
        super::write_refusal(path);
    }
    assert_eq!([&marker, &document, &target].map(|path| std::fs::read_to_string(path).unwrap_or_default()), ["refused", "text", ""]);
    assert!(link.is_symlink() && !missing.exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_refusal_that_blocks_holds_up_the_exit_but_not_its_caller() {
    let (release, blocked) = std::sync::mpsc::channel::<()>();
    let (written, blocked) = (std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)), std::sync::Mutex::new(blocked));
    let done = written.clone();
    super::write_on(std::thread::Builder::new(), move || {
        let _ = blocked.lock().unwrap().recv_timeout(std::time::Duration::from_secs(30));
        done.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    assert!(!written.load(std::sync::atomic::Ordering::SeqCst));
    // Released only once the wait found it unfinished.
    let mut waited = false;
    super::wait_for_refusals_with(|| {
        waited = true;
        let _ = release.send(());
    });
    assert!(waited && written.load(std::sync::atomic::Ordering::SeqCst));
}

#[cfg(unix)]
#[test]
fn a_refusal_is_written_though_no_thread_starts() {
    let written = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let done = written.clone();
    // More stack than there is address space.
    super::write_on(std::thread::Builder::new().stack_size(1 << 50), move || done.store(true, std::sync::atomic::Ordering::SeqCst));
    assert!(written.load(std::sync::atomic::Ordering::SeqCst));
}

/// windowsMainService.ts `onUNCHostNotAllowed`: Cancel opens nothing, Learn More asks again, Allow opens the path.
#[cfg(unix)]
#[gpui::test]
fn a_path_on_a_refused_unc_host_asks_before_it_opens(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("unc", cx);
    let (unc, host) = on_unc_host(&dir.join("a.txt"));
    files::unc::restrict_unc_access_on_this_thread(Some(&[]));
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.update_user_setting("window.dialogStyle", "custom".into());
        workbench.open_window(vec![super::super::workspace_actions::Openable::of(unc.clone())], None, false, window, cx)
    });
    cx.run_until_parked();
    let shown = |cx: &mut VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.dialogs.iter().map(|shown| shown.dialog.message.clone()).collect::<Vec<_>>());
    assert_eq!(shown(cx), [format!("The host '{host}' was not found in the list of allowed hosts. Do you want to allow it anyway?")]);
    workbench.update(cx, |workbench, cx| workbench.close_custom_dialog(2, cx));
    cx.run_until_parked();
    assert!(shown(cx).is_empty());
    assert!(workbench.read_with(cx, |workbench, _| workbench.editors.active().is_none()));

    workbench.update_in(cx, |workbench, window, cx| workbench.open_window(vec![super::super::workspace_actions::Openable::of(unc.clone())], None, false, window, cx));
    cx.run_until_parked();
    workbench.update(cx, |workbench, cx| workbench.close_custom_dialog(1, cx));
    cx.run_until_parked();
    assert_eq!(shown(cx).len(), 1, "Learn More shows the dialog again");
    workbench.update(cx, |workbench, cx| workbench.close_custom_dialog(0, cx));
    cx.run_until_parked();
    assert!(shown(cx).is_empty());
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().document().path.clone()), unc);
    assert!(files::unc::is_unc_access_allowed(&unc));
    files::unc::restrict_unc_access_on_this_thread(None);
    std::fs::remove_dir_all(&dir).unwrap();
}

fn open(workbench: &gpui::Entity<Workbench>, cx: &mut VisualTestContext, command_line: CommandLine) {
    workbench.update_in(cx, |workbench, window, cx| workbench.open_command_line_files(command_line.files, None, window, cx));
    cx.run_until_parked();
}

fn run(workbench: &gpui::Entity<Workbench>, cx: &mut VisualTestContext, command: &str) {
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command(command, Vec::new(), window, cx)));
    cx.run_until_parked();
}

#[test]
fn startup_opens_each_folder_and_sends_files_only_to_the_first_window() {
    let dir = std::env::temp_dir().join(format!("code-gpui-cli-startup-{}", std::process::id()));
    for folder in ["a", "b"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
    }
    let development = Some(crate::ExtensionDevelopment { extension_path: dir.join("extension"), tests_path: Some(dir.join("tests")) });
    for args in [&["--add", "a", "a", "b", "file.txt"][..], &["a", "b", "a", "file.txt"]] {
        let args = [args, &["--wait", "--waitMarkerFilePath", "/tmp/marker", "--extensionEnvironment={\"MODE\":\"test\"}", "--inspect-brk-extensions=9333", "--debugId=session"]].concat();
        let host_debug = exthost::extension_development::ExtensionHostDebug::from_args(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>());
        let mut requests = crate::startup_requests(command_line(&args, &dir), crate::WindowRequest { development: development.clone(), host_debug: host_debug.clone(), ..Default::default() });
        let first = requests.next().unwrap();
        assert_eq!(first.workspace, Some(config::workspace::Workspace::folder(dir.join("a"))));
        assert_eq!(first.development, development);
        assert_eq!(first.host_debug, host_debug);
        assert_eq!(first.host_debug.env, vec![("MODE".to_owned(), "test".to_owned())]);
        assert_eq!(first.files.open[0].path, dir.join("file.txt"));
        assert_eq!(first.files.wait.unwrap().marker, Some(PathBuf::from("/tmp/marker")));
        let second = requests.next().unwrap();
        assert_eq!(second.workspace, Some(config::workspace::Workspace::folder(dir.join("b"))));
        assert_eq!(second.development, development);
        assert_eq!(second.host_debug, exthost::extension_development::ExtensionHostDebug { env: first.host_debug.env.clone(), ..Default::default() });
        assert!(second.files.is_empty() && second.files.wait.is_none());
        assert!(requests.next().is_none());
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn startup_continues_after_a_failed_window_and_returns_the_files_window_for_focus() {
    let dir = std::env::temp_dir().join(format!("code-gpui-cli-focus-{}", std::process::id()));
    for folder in ["a", "b", "c"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
    }
    let requests = crate::startup_requests(command_line(&["a", "b", "c", "file.txt"], &dir), crate::WindowRequest::default());
    let mut attempts = 0;
    let result = crate::open_startup_windows(requests, |_| {
        attempts += 1;
        if attempts == 2 {
            anyhow::bail!("workspace storage unavailable");
        }
        Ok(attempts)
    });
    assert_eq!(attempts, 3);
    assert_eq!(result, (2, Some(1)));

    let requests = crate::startup_requests(command_line(&["a", "b"], &dir), crate::WindowRequest::default());
    assert_eq!(crate::open_startup_windows(requests, |_| Ok(())), (2, None));
    assert_eq!(crate::open_startup_windows(std::iter::once(crate::WindowRequest::default()), |_| Err::<(), _>(anyhow::anyhow!("storage unavailable"))), (0, None));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_failed_files_window_refuses_the_wait_of_the_command_line() {
    let dir = std::env::temp_dir().join(format!("code-gpui-cli-wait-{}", std::process::id()));
    for folder in ["a", "b"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
    }
    let marker = dir.join("marker");
    let marked = |fails: usize| {
        std::fs::write(&marker, "").unwrap();
        let requests = crate::startup_requests(command_line(&["a", "b", "file.txt", "--wait", "--waitMarkerFilePath", &marker.to_string_lossy()], &dir), crate::WindowRequest::default());
        let mut attempts = 0;
        crate::open_startup_windows(requests, |request| {
            attempts += 1;
            crate::refuse_unopened(request, |_| {
                anyhow::ensure!(attempts != fails, "workspace storage unavailable");
                Ok(())
            })
        });
        super::wait_for_refusals();
        std::fs::read_to_string(&marker).unwrap()
    };
    assert_eq!(marked(1), "refused", "no window waits for the files");
    assert_eq!(marked(2), "", "the first window still waits for its files");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn add_without_a_window_opens_a_directory_with_a_workspace_extension_as_a_folder() {
    let dir = std::env::temp_dir().join(format!("code-gpui-cli-extension-{}", std::process::id()));
    let folder = dir.join("a.code-workspace");
    std::fs::create_dir_all(&folder).unwrap();
    let mut requests = crate::startup_requests(command_line(&["--add", "a.code-workspace"], &dir), crate::WindowRequest::default());
    assert_eq!(requests.next().unwrap().workspace, Some(config::workspace::Workspace::folder(folder)));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_command_line_sorts_folders_files_and_the_wait_marker() {
    let dir = std::env::temp_dir().join(format!("code-gpui-cli-sort-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("folder")).unwrap();
    for file in ["a.txt", "b.txt"] {
        std::fs::write(dir.join(file), "").unwrap();
    }

    let opened = command_line(&["folder", "a.txt", "missing.txt", "missing.code-workspace", "-r", "--wait", "--waitMarkerFilePath", "/tmp/marker"], &dir);
    assert_eq!(opened.workspaces, vec![dir.join("folder")]);
    let files = ["a.txt", "missing.txt", "missing.code-workspace"].map(|file| dir.join(file));
    assert_eq!(opened.files.open.iter().map(|file| file.path.clone()).collect::<Vec<_>>(), files);
    assert_eq!(wait_marker(&opened), Some(PathBuf::from("/tmp/marker")));
    assert!(opened.reuse_window);

    let added = command_line(&["-a", "folder"], &dir);
    assert_eq!((added.workspaces, added.folders_to_add), (Vec::new(), vec![dir.join("folder")]));

    // No window to add to (first start, or the last one closed): the folders open as workspaces, none are added.
    let mut add_first_start = command_line(&["-a", "folder"], &dir);
    add_first_start.without_window();
    assert_eq!((add_first_start.workspaces, add_first_start.folders_to_add), (vec![dir.join("folder")], Vec::new()));

    let removed = command_line(&["--remove", "folder"], &dir);
    assert_eq!((removed.workspaces, removed.folders_to_add, removed.folders_to_remove), (Vec::new(), Vec::new(), vec![dir.join("folder")]));

    // No window to remove from (first start, or the last one closed): the folders open as workspaces, none are removed.
    let mut first_start = command_line(&["--remove", "folder"], &dir);
    first_start.without_window();
    assert_eq!((first_start.workspaces, first_start.folders_to_remove), (vec![dir.join("folder")], Vec::new()));

    // `--remove --folder-uri` leaves the window's folder; with no window it opens like a plain `--folder-uri`.
    let mut by_uri = command_line(&["--remove", "--folder-uri", "vscode-vfs://github/a/b"], &dir);
    assert_eq!((by_uri.folder_uris.len(), by_uri.folder_uris_to_remove.len()), (0, 1));
    by_uri.without_window();
    assert_eq!((by_uri.folder_uris.len(), by_uri.folder_uris_to_remove.len()), (1, 0));

    let diffed = command_line(&["-d", "a.txt", "b.txt"], &dir);
    assert_eq!((diffed.files.diff, diffed.files.open), (vec![dir.join("a.txt"), dir.join("b.txt")], Vec::new()));

    // cli.ts sets the marker only with `--wait`.
    assert!(command_line(&["a.txt", "--waitMarkerFilePath", "/tmp/marker"], &dir).files.wait.is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[gpui::test]
fn goto_opens_the_file_at_its_line_and_column(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("goto", cx);
    open(&workbench, cx, command_line(&["-g", "b.txt:2:3"], &dir));

    let (path, head) = workbench.read_with(cx, |workbench, _| {
        let editor = workbench.editors.active().unwrap();
        (editor.document().path.clone(), editor.selections[0].head)
    });
    assert_eq!(path, dir.join("b.txt"));
    assert_eq!((head.line, head.column), (1, 2));
}

#[gpui::test]
fn diff_and_merge_open_their_editors(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("diff-merge", cx);
    open(&workbench, cx, command_line(&["--diff", "a.txt", "b.txt"], &dir));
    let diff = workbench.read_with(cx, |workbench, _| workbench.editors.active_diff().map(|diff| (diff.original.path.clone(), diff.modified.path.clone())));
    assert_eq!(diff, Some((dir.join("a.txt"), dir.join("b.txt"))));

    open(&workbench, cx, command_line(&["--merge", "a.txt", "b.txt", "c.txt", "d.txt"], &dir));
    let result = workbench.read_with(cx, |workbench, _| workbench.editors.active_merge().map(|merge| merge.result.path.clone()));
    assert_eq!(result, Some(dir.join("d.txt")));
}

#[gpui::test]
fn the_wait_marker_is_deleted_once_its_editors_close(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("wait", cx);
    let marker = dir.join("marker");
    std::fs::write(&marker, "").unwrap();
    open(&workbench, cx, command_line(&["--wait", "--waitMarkerFilePath", &marker.to_string_lossy(), "a.txt", "b.txt"], &dir));

    run(&workbench, cx, "workbench.action.closeActiveEditor");
    assert!(marker.exists(), "one waited file is still open");
    run(&workbench, cx, "workbench.action.closeActiveEditor");
    assert!(!marker.exists());
}

#[gpui::test]
fn a_wait_whose_editors_all_fail_to_open_is_refused(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("wait-failed", cx);
    let marker = dir.join("marker");
    std::fs::write(&marker, "").unwrap();
    let merge = command_line(&["--wait", "--waitMarkerFilePath", &marker.to_string_lossy(), "--merge", "a.txt", "b.txt", "c.txt", "d.txt"], &dir);
    std::fs::remove_file(dir.join("b.txt")).unwrap();
    open(&workbench, cx, merge);
    assert!(workbench.read_with(cx, |workbench, _| workbench.editors.active_merge().is_none()));
    super::wait_for_refusals();
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "refused");
}

#[test]
fn a_wait_ends_as_complete_once_one_of_its_files_opened() {
    use futures::FutureExt;
    for (opened, left) in [(true, None), (false, Some("refused".to_owned()))] {
        let marker = std::env::temp_dir().join(format!("rscode-wait-one-of-two-{opened}-{}", std::process::id()));
        std::fs::write(&marker, "").unwrap();
        let wait = super::Wait { marker: Some(marker.clone()), ..Default::default() };
        let (_still_opening, pending) = futures::channel::oneshot::channel();
        let other = if opened { Ok(serde_json::Value::Null) } else { Err(serde_json::Value::Null) };
        let opening = super::OpeningWait::new(wait, vec![(Vec::new(), super::Outcome::Pending(pending)), (Vec::new(), super::Outcome::Ready(other))]);
        assert!(opening.settle().now_or_never().is_none());
        opening.end();
        super::wait_for_refusals();
        assert_eq!(std::fs::read_to_string(&marker).ok(), left);
        let _ = std::fs::remove_file(&marker);
    }
}

fn contribute_notebooks(workbench: &gpui::Entity<Workbench>, cx: &mut VisualTestContext) {
    workbench.update(cx, |workbench, _| workbench.extensions.push(scan_extension(&workbench.app_root.join("extensions/ipynb"), true).unwrap()));
}

/// The test's extension host does not answer, so the notebook has no serializer.
#[gpui::test]
fn a_wait_whose_notebook_fails_to_open_is_refused(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("wait-notebook-failed", cx);
    contribute_notebooks(&workbench, cx);
    std::fs::write(dir.join("a.ipynb"), "{}").unwrap();
    let marker = dir.join("marker");
    let cache = ["*.ipynb".to_owned()];
    for startup in [None, Some((&cache[..], true))] {
        std::fs::write(&marker, "").unwrap();
        let files = command_line(&["--wait", "--waitMarkerFilePath", &marker.to_string_lossy(), "a.ipynb"], &dir).files;
        workbench.update_in(cx, |workbench, window, cx| workbench.open_command_line_files(files, startup, window, cx));
        cx.run_until_parked();
        super::wait_for_refusals();
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "refused");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// The test's extension host does not answer, so a.ipynb fails to open; without `last`, a.txt closes before that.
#[gpui::test]
fn a_file_that_fails_to_open_does_not_hold_the_wait_of_another(cx: &mut TestAppContext) {
    for last in [true, false] {
        let (dir, workbench, cx) = workbench_in("wait-one-failed", cx);
        contribute_notebooks(&workbench, cx);
        std::fs::write(dir.join("a.ipynb"), "{}").unwrap();
        let marker = dir.join("marker");
        std::fs::write(&marker, "").unwrap();
        let files = command_line(&["--wait", "--waitMarkerFilePath", &marker.to_string_lossy(), "a.ipynb", "a.txt"], &dir).files;
        workbench.update_in(cx, |workbench, window, cx| {
            workbench.open_command_line_files(files, None, window, cx);
            workbench.release_closed_wait_files();
            if !last {
                workbench.editors.close(0);
                workbench.release_closed_wait_files();
            }
        });
        if last {
            cx.run_until_parked();
            assert_eq!(std::fs::read_to_string(&marker).unwrap(), "", "a.txt is still open");
            run(&workbench, cx, "workbench.action.closeActiveEditor");
        }
        cx.run_until_parked();
        assert!(!marker.exists(), "a.txt closed last: {last}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

/// The window closes between the answer and the task that waits for it.
#[gpui::test]
fn a_window_that_closes_as_an_open_answers_counts_its_answer(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("wait-answered", cx);
    let marker = dir.join("marker");
    for (answer, left) in [(Ok(json!(null)), None), (Err(json!(null)), Some("refused".to_owned()))] {
        std::fs::write(&marker, "").unwrap();
        let wait = super::Wait { marker: Some(marker.clone()), ..Default::default() };
        let (reply, pending) = futures::channel::oneshot::channel();
        let opening = std::rc::Rc::new(super::OpeningWait::new(wait, vec![(vec![dir.join("a.txt")], super::Outcome::Pending(pending))]));
        workbench.update(cx, |workbench, _| {
            workbench.opening_waits.push(opening);
            reply.send(answer).unwrap();
            workbench.delete_wait_markers();
        });
        super::wait_for_refusals();
        assert_eq!(std::fs::read_to_string(&marker).ok(), left);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_wait_whose_notebook_opened_goes_on(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("wait-notebook", cx);
    std::fs::write(dir.join("a.ipynb"), "{}").unwrap();
    let (marker, _) = wait_on_notebook("a.ipynb", &dir, &workbench, cx);
    assert_eq!(workbench.read_with(cx, |workbench, _| (workbench.wait_files.len(), workbench.opening_waits.len())), (1, 0));
    run(&workbench, cx, "workbench.action.closeActiveEditor");
    assert!(!marker.exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_window_that_ends_right_after_an_editor_opened_completes_the_wait(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("wait-opened", cx);
    let marker = dir.join("marker");
    for file in [&["--goto", "a.txt:2"][..], &["b.txt"], &["missing.txt"]] {
        std::fs::write(&marker, "").unwrap();
        let marker_path = marker.to_string_lossy();
        let files = command_line(&[&["--wait", "--waitMarkerFilePath", &marker_path], file].concat(), &dir).files;
        workbench.update_in(cx, |workbench, window, cx| {
            workbench.open_command_line_files(files, None, window, cx);
            workbench.delete_wait_markers();
        });
        cx.run_until_parked();
        super::wait_for_refusals();
        assert!(!marker.exists(), "{file:?}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// Opens `file` twice with `--wait`, as a first instance and as a second one, and lets `end` run before its editor opens.
#[cfg(unix)]
fn refused_while_opening(file: &str, name: &str, cx: &mut TestAppContext, end: impl FnOnce(gpui::Entity<Workbench>, &mut VisualTestContext)) {
    let (dir, workbench, cx) = workbench_in(name, cx);
    let marker = dir.join("marker");
    std::fs::write(&marker, "").unwrap();
    contribute_notebooks(&workbench, cx);
    std::fs::write(dir.join("a.ipynb"), "{}").unwrap();
    let first = command_line(&["--wait", "--waitMarkerFilePath", &marker.to_string_lossy(), file], &dir);
    let (answer, mut instance) = crate::launch::Answer::pair();
    instance.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
    let mut second = first.files.clone();
    second.wait.as_mut().unwrap().launch = Some(answer);
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.open_command_line_files(first.files, None, window, cx);
        workbench.open_command_line_files(second, None, window, cx);
        assert_eq!(workbench.opening_waits.len(), 2);
    });
    end(workbench, cx);
    cx.run_until_parked();
    super::wait_for_refusals();
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "refused");
    let mut answered = String::new();
    std::io::Read::read_to_string(&mut instance, &mut answered).unwrap();
    assert_eq!(answered, "refused\n");
    std::fs::remove_dir_all(dir).unwrap();
}

/// A close, a load in the window and a quit each call `delete_wait_markers`.
#[cfg(unix)]
#[gpui::test]
fn a_window_that_ends_while_files_open_refuses_their_wait(cx: &mut TestAppContext) {
    for (file, name) in [("a.ipynb", "wait-opening"), ("missing.ipynb", "wait-opening-missing")] {
        refused_while_opening(file, name, cx, |workbench, cx| workbench.update(cx, |workbench, _| workbench.delete_wait_markers()));
    }
}

#[cfg(unix)]
#[gpui::test]
fn a_workbench_released_while_files_open_refuses_their_wait(cx: &mut TestAppContext) {
    refused_while_opening("a.ipynb", "wait-released", cx, |workbench, cx| {
        let released = workbench.downgrade();
        drop(workbench);
        cx.update(|window, _| window.remove_window());
        assert!(released.upgrade().is_none());
    });
}

/// editor.ts `whenEditorClosed`: the first close of an editor of the file releases the wait, a move does not.
#[gpui::test]
fn the_wait_marker_is_deleted_when_one_of_two_editors_of_its_file_closes(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("wait-groups", cx);
    let marker = dir.join("marker");
    std::fs::write(&marker, "").unwrap();
    open(&workbench, cx, command_line(&["--wait", "--waitMarkerFilePath", &marker.to_string_lossy(), "a.txt"], &dir));

    run(&workbench, cx, "workbench.action.moveEditorToRightGroup");
    assert!(marker.exists(), "a move is not a close");
    run(&workbench, cx, "workbench.action.splitEditor");
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.groups_in_grid_order().len()), 2);
    run(&workbench, cx, "workbench.action.closeActiveEditor");
    assert!(!marker.exists());
}

/// Opens `file` as a notebook with `--wait`; the marker, and the key of the notebook's model.
fn wait_on_notebook(file: &str, dir: &Path, workbench: &gpui::Entity<Workbench>, cx: &mut VisualTestContext) -> (PathBuf, String) {
    contribute_notebooks(workbench, cx);
    let marker = dir.join("marker");
    std::fs::write(&marker, "").unwrap();
    let files = command_line(&["--wait", "--waitMarkerFilePath", &marker.to_string_lossy(), file], dir).files;
    let scheme = if dir.join(file).exists() { "file" } else { "untitled" };
    let uri = crate::editor::uri_value(scheme, &dir.join(file));
    let key = crate::notebook::uri_string(&uri);
    workbench.update_in(cx, |workbench, window, cx| {
        // As once its serializer answered; one that is not held is released at once.
        workbench.host.notebooks.held.push(key.clone());
        workbench.add_notebook(uri, "jupyter-notebook", &serde_json::json!({ "cells": [], "metadata": {} }), false, cx);
        workbench.open_command_line_files(files, None, window, cx);
        workbench.host.notebooks.held.clear();
    });
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "");
    (marker, key)
}

#[gpui::test]
fn the_wait_marker_is_deleted_once_a_notebook_or_media_tab_closes(cx: &mut TestAppContext) {
    for file in ["a.ipynb", "missing.ipynb", "a.png"] {
        let (dir, workbench, cx) = workbench_in("wait-tab", cx);
        std::fs::write(dir.join("a.ipynb"), "{}").unwrap();
        std::fs::write(dir.join("a.png"), "").unwrap();
        let marker = match file {
            "a.png" => {
                let marker = dir.join("marker");
                std::fs::write(&marker, "").unwrap();
                open(&workbench, cx, command_line(&["--wait", "--waitMarkerFilePath", &marker.to_string_lossy(), file], &dir));
                marker
            }
            _ => wait_on_notebook(file, &dir, &workbench, cx).0,
        };
        assert_eq!(workbench.read_with(cx, |workbench, _| workbench.editors.active_tab().unwrap().document().scheme == "file"), false, "{file}: not a text editor");
        run(&workbench, cx, "workbench.action.moveEditorToRightGroup");
        assert!(marker.exists(), "{file}: a move is not a close");
        run(&workbench, cx, "workbench.action.closeActiveEditor");
        assert!(!marker.exists(), "{file}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[gpui::test]
fn the_wait_marker_waits_for_the_dirty_notebook_to_be_saved(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("wait-dirty-notebook", cx);
    std::fs::write(dir.join("a.ipynb"), "{}").unwrap();
    let (marker, key) = wait_on_notebook("a.ipynb", &dir, &workbench, cx);
    // As when an auto save goes on after the tab closed.
    let set_dirty = |dirty: bool, cx: &mut VisualTestContext| {
        workbench.update(cx, |workbench, cx| {
            workbench.host.notebooks.model_mut(&key).unwrap().dirty = dirty;
            cx.notify();
        });
        cx.run_until_parked();
    };
    set_dirty(true, cx);
    workbench.update(cx, |workbench, cx| {
        workbench.editors.close(0);
        workbench.editors_changed(cx);
    });
    cx.run_until_parked();
    assert!(marker.exists(), "the notebook is still dirty");
    set_dirty(false, cx);
    assert!(!marker.exists());
    std::fs::remove_dir_all(dir).unwrap();
}

/// Opens a.bin with `--wait` in the custom editor `register` provides; the marker, and the host's messages, unanswered.
fn wait_on_custom_editor(register: &str, startup: bool, dir: &Path, workbench: &gpui::Entity<Workbench>, cx: &mut VisualTestContext) -> (PathBuf, std::sync::mpsc::Receiver<HostMessage>) {
    let extension = dir.join("extension");
    std::fs::create_dir_all(&extension).unwrap();
    let editors = json!([{ "viewType": "test.edit", "displayName": "Test", "selector": [{ "filenamePattern": "*.bin" }] }]);
    std::fs::write(extension.join("package.json"), json!({ "name": "edit", "publisher": "test", "version": "1.0.0", "engines": { "vscode": "*" }, "contributes": { "customEditors": editors } }).to_string()).unwrap();
    std::fs::write(dir.join("a.bin"), "a").unwrap();
    let marker = dir.join("marker");
    std::fs::write(&marker, "").unwrap();
    let files = command_line(&["--wait", "--waitMarkerFilePath", &marker.to_string_lossy(), "a.bin"], dir).files;
    let (sender, receiver) = std::sync::mpsc::channel();
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.host = HostSync::new(sender);
        workbench.extensions.push(scan_extension(&extension, false).unwrap());
        let provider = [json!({ "id": "test.edit", "location": { "scheme": "file", "path": "/ext" } }), json!("test.edit"), json!({}), json!({}), json!(false), json!(false)];
        drop(workbench.handle_custom_editors_request(register, &provider, window, cx));
        let cache = ["*.bin".to_owned()];
        workbench.open_command_line_files(files, startup.then_some((&cache[..], true)), window, cx);
    });
    cx.run_until_parked();
    assert_eq!(workbench.read_with(cx, |workbench, _| (workbench.editors.editors.len(), workbench.opening_waits.len())), (1, 1), "its tab shows while it resolves");
    (marker, receiver)
}

/// Answers the calls that create a custom document and resolve its editor.
fn resolve_custom_editor(host: &std::sync::mpsc::Receiver<HostMessage>, cx: &mut VisualTestContext) {
    let mut resolved = false;
    while let Ok(message) = host.try_recv() {
        if matches!(message.method, "$createCustomDocument" | "$resolveCustomEditor") {
            resolved |= message.method == "$resolveCustomEditor";
            let _ = message.reply.unwrap().send(Ok(json!({ "editable": true })));
            cx.run_until_parked();
        }
    }
    assert!(resolved);
}

const PROVIDERS: [&str; 2] = ["$registerTextEditorProvider", "$registerCustomEditorProvider"];

#[gpui::test]
fn the_wait_marker_is_deleted_once_a_custom_editor_closes(cx: &mut TestAppContext) {
    for register in PROVIDERS {
        let (dir, workbench, cx) = workbench_in("wait-custom", cx);
        let (marker, host) = wait_on_custom_editor(register, false, &dir, &workbench, cx);
        resolve_custom_editor(&host, cx);
        assert!(marker.exists(), "{register}: its editor is open");
        run(&workbench, cx, "workbench.action.closeActiveEditor");
        assert!(!marker.exists(), "{register}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[gpui::test]
fn a_custom_editor_closed_while_it_resolves_ends_its_wait(cx: &mut TestAppContext) {
    for (register, startup) in PROVIDERS.into_iter().flat_map(|register| [(register, false), (register, true)]) {
        let (dir, workbench, cx) = workbench_in("wait-custom-closed", cx);
        let (marker, host) = wait_on_custom_editor(register, startup, &dir, &workbench, cx);
        run(&workbench, cx, "workbench.action.closeActiveEditor");
        assert!(workbench.read_with(cx, |workbench, _| workbench.editors.editors.is_empty()));
        assert!(!marker.exists(), "{register}, startup {startup}: the host has not answered");
        resolve_custom_editor(&host, cx);
        assert!(workbench.read_with(cx, |workbench, _| workbench.editors.editors.is_empty() && workbench.wait_files.is_empty()));
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[gpui::test]
fn a_custom_editor_opened_again_while_another_resolves_keeps_the_wait(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("wait-custom-again", cx);
    let (first_marker, host) = wait_on_custom_editor("$registerCustomEditorProvider", false, &dir, &workbench, cx);
    std::fs::write(dir.join("b.bin"), "b").unwrap();
    let marker = dir.join("second-marker");
    std::fs::write(&marker, "").unwrap();
    let files = command_line(&["--wait", "--waitMarkerFilePath", &marker.to_string_lossy(), "b.bin", "a.bin"], &dir).files;
    workbench.update_in(cx, |workbench, window, cx| workbench.open_command_line_files(files, None, window, cx));
    cx.run_until_parked();
    run(&workbench, cx, "workbench.action.closeActiveEditor");
    assert!(!first_marker.exists());
    assert!(marker.exists(), "b.bin still resolves");
    workbench.update_in(cx, |workbench, window, cx| workbench.open_file(dir.join("a.bin"), true, window, cx));
    resolve_custom_editor(&host, cx);
    workbench.update_in(cx, |workbench, window, cx| workbench.open_file(dir.join("b.bin"), true, window, cx));
    run(&workbench, cx, "workbench.action.closeActiveEditor");
    assert!(marker.exists(), "a.bin is open again");
    run(&workbench, cx, "workbench.action.closeActiveEditor");
    assert!(!marker.exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_window_that_ends_right_after_an_open_custom_editor_showed_completes_the_wait(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("wait-custom-open", cx);
    let (_, host) = wait_on_custom_editor("$registerCustomEditorProvider", false, &dir, &workbench, cx);
    resolve_custom_editor(&host, cx);
    let marker = dir.join("second-marker");
    let uri = crate::editor::uri_value("file", &dir.join("a.bin"));
    for replacing in [false, true] {
        std::fs::write(&marker, "").unwrap();
        let files = command_line(&["--wait", "--waitMarkerFilePath", &marker.to_string_lossy(), "a.bin"], &dir).files;
        let (_replacement, pending) = futures::channel::oneshot::channel();
        workbench.update_in(cx, |workbench, window, cx| {
            if replacing {
                drop(workbench.end_wait_unless_replaced(&uri, super::Outcome::Pending(pending), cx));
            }
            workbench.open_command_line_files(files, None, window, cx);
            workbench.delete_wait_markers();
        });
        cx.run_until_parked();
        super::wait_for_refusals();
        assert!(!marker.exists(), "a replacement is pending: {replacing}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// editor.ts `whenEditorClosed`, `EditorCloseContext.REPLACE`: another editor of the file takes the tab's place.
#[gpui::test]
fn reopening_a_waited_file_with_another_editor_is_not_a_close(cx: &mut TestAppContext) {
    for (file, first) in [("a.ipynb", "jupyter-notebook"), ("a.png", "imagePreview.previewEditor")] {
        let (dir, workbench, cx) = workbench_in("wait-reopen", cx);
        std::fs::write(dir.join("a.ipynb"), "{}").unwrap();
        std::fs::write(dir.join("a.png"), "").unwrap();
        let marker = dir.join("marker");
        if first == "jupyter-notebook" {
            wait_on_notebook(file, &dir, &workbench, cx);
        } else {
            std::fs::write(&marker, "").unwrap();
            open(&workbench, cx, command_line(&["--wait", "--waitMarkerFilePath", &marker.to_string_lossy(), file], &dir));
        }
        run(&workbench, cx, "workbench.action.reopenTextEditor");
        assert_eq!(workbench.read_with(cx, |workbench, _| workbench.editors.active_tab().unwrap().document().scheme.clone()), "file");
        assert!(marker.exists(), "{file}: its text editor is open");
        run(&workbench, cx, "workbench.action.closeActiveEditor");
        assert!(!marker.exists(), "{file}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

/// Answers the calls that read a notebook file.
fn answer_notebook(host: &std::sync::mpsc::Receiver<HostMessage>, cx: &mut VisualTestContext) {
    while let Ok(message) = host.try_recv() {
        let answer = match message.method {
            "resolveTextContent" => json!("{}"),
            "$dataToNotebook" => json!({ "cells": [], "metadata": {} }),
            _ => continue,
        };
        let _ = message.reply.unwrap().send(Ok(answer));
        cx.run_until_parked();
    }
}

/// Replaces the editor of a waited `file` with a notebook editor by `replace`: the wait ends once that one closes, or at
/// once when it fails to open.
fn replace_with_notebook(file: &str, cx: &mut TestAppContext, replace: impl Fn(&Path, &str, &gpui::Entity<Workbench>, &mut VisualTestContext)) {
    // The first round's window stays open: the second one's notebook opens in its own window.
    for opens in [true, false] {
        let (dir, workbench, cx) = workbench_in(&format!("wait-replace-{file}"), cx);
        std::fs::write(dir.join("a.ipynb"), "{}").unwrap();
        let (sender, host) = std::sync::mpsc::channel();
        workbench.update(cx, |workbench, _| {
            workbench.host = HostSync::new(sender);
            workbench.host.notebooks.serializers.push(crate::notebook::Serializer { handle: 1, view_type: "jupyter-notebook".into(), options: json!({}), registration: json!({}) });
        });
        let (marker, key) = wait_on_notebook(file, &dir, &workbench, cx);
        replace(&dir, &key, &workbench, cx);
        cx.run_until_parked();
        assert!(workbench.read_with(cx, |workbench, _| workbench.editors.editors.is_empty()), "the notebook is still read");
        assert!(marker.exists(), "{file}: its notebook may open");
        if opens {
            answer_notebook(&host, cx);
            let shown = workbench.read_with(cx, |workbench, _| workbench.editors.active_tab().unwrap().document().path.clone());
            assert_eq!(shown, PathBuf::from(crate::notebook::uri_string(&crate::editor::uri_value("file", &dir.join(file)))));
            assert!(marker.exists(), "{file}: its notebook is open");
            run(&workbench, cx, "workbench.action.closeActiveEditor");
        } else {
            drop(host);
            cx.run_until_parked();
            assert!(workbench.read_with(cx, |workbench, _| workbench.editors.editors.is_empty()));
        }
        assert!(!marker.exists(), "{file}, opens {opens}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[gpui::test]
fn saving_a_waited_new_notebook_to_its_path_waits_for_the_saved_one(cx: &mut TestAppContext) {
    replace_with_notebook("missing.ipynb", cx, |dir, key, workbench, cx| {
        let target = dir.join("missing.ipynb");
        let source = crate::editor::uri_value("untitled", &target);
        workbench.update(cx, |workbench, cx| workbench.replace_notebook_editor(key, &source, true, &target, "jupyter-notebook", cx));
    });
}

#[gpui::test]
fn reopening_a_waited_file_as_a_notebook_waits_for_the_notebook(cx: &mut TestAppContext) {
    replace_with_notebook("a.ipynb", cx, |dir, _, workbench, cx| {
        run(workbench, cx, "workbench.action.reopenTextEditor");
        let uri = crate::editor::uri_value("file", &dir.join("a.ipynb"));
        workbench.update_in(cx, |workbench, window, cx| drop(workbench.reopen_with(&uri, "default", "jupyter-notebook", false, window, cx)));
    });
}

/// A replacement that fails leaves the wait to a later open of the file: another replacement, or one with no tab to replace.
#[gpui::test]
fn a_failed_replacement_keeps_the_wait_while_the_file_opens_again(cx: &mut TestAppContext) {
    for (again, opens) in [("reopened", true), ("reopened", false), ("opened", true), ("opened", false)] {
        let (dir, workbench, cx) = workbench_in("wait-replace-again", cx);
        std::fs::write(dir.join("a.ipynb"), "{}").unwrap();
        let (sender, host) = std::sync::mpsc::channel();
        workbench.update(cx, |workbench, _| {
            workbench.host = HostSync::new(sender);
            workbench.host.notebooks.serializers.push(crate::notebook::Serializer { handle: 1, view_type: "jupyter-notebook".into(), options: json!({}), registration: json!({}) });
        });
        let (marker, _) = wait_on_notebook("a.ipynb", &dir, &workbench, cx);
        let uri = crate::editor::uri_value("file", &dir.join("a.ipynb"));
        let as_text = |cx: &mut VisualTestContext| workbench.update_in(cx, |workbench, window, cx| drop(workbench.open_with_resolver(&uri, Some("default"), json!({}), window, cx)));
        let reopen = |cx: &mut VisualTestContext| {
            workbench.update_in(cx, |workbench, window, cx| drop(workbench.reopen_with(&uri, "default", "jupyter-notebook", false, window, cx)));
            cx.run_until_parked();
        };
        run(&workbench, cx, "workbench.action.reopenTextEditor");
        reopen(cx);
        match again {
            "reopened" => {
                as_text(cx);
                cx.run_until_parked();
                reopen(cx);
            }
            _ => workbench.update_in(cx, |workbench, window, cx| drop(workbench.open_with_resolver(&uri, Some("jupyter-notebook"), json!({}), window, cx))),
        }
        cx.run_until_parked();
        assert!(workbench.read_with(cx, |workbench, _| workbench.editors.editors.is_empty()), "{again}: both are still read");
        let mut reads: Vec<HostMessage> = host.try_iter().filter(|message| message.method == "resolveTextContent").collect();
        assert_eq!(reads.len(), 2, "{again}");
        let _ = reads.remove(0).reply.unwrap().send(Err(json!("unreadable")));
        cx.run_until_parked();
        assert!(marker.exists(), "{again}: the second open is pending");
        let _ = reads.remove(0).reply.unwrap().send(if opens { Ok(json!("{}")) } else { Err(json!("unreadable")) });
        cx.run_until_parked();
        if opens {
            answer_notebook(&host, cx);
            assert!(marker.exists(), "{again}: its notebook is open");
            run(&workbench, cx, "workbench.action.closeActiveEditor");
        }
        assert!(!marker.exists(), "{again}, opens {opens}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

/// A custom editor has no tab until its provider registers.
#[gpui::test]
fn a_failed_replacement_keeps_the_wait_while_a_custom_editor_opens(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("wait-replace-custom", cx);
    std::fs::write(dir.join("a.ipynb"), "{}").unwrap();
    let (marker, _) = wait_on_notebook("a.ipynb", &dir, &workbench, cx);
    let uri = crate::editor::uri_value("file", &dir.join("a.ipynb"));
    run(&workbench, cx, "workbench.action.reopenTextEditor");
    let (sender, host) = std::sync::mpsc::channel();
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.host = HostSync::new(sender);
        drop(workbench.reopen_with(&uri, "default", "jupyter-notebook", false, window, cx));
        drop(workbench.open_custom_editor("test.edit".into(), uri.clone(), None, json!({}), window, cx));
    });
    cx.run_until_parked();
    drop(host);
    cx.run_until_parked();
    assert!(marker.exists(), "the custom editor may open");
    let provider = [json!({ "id": "test.edit", "location": { "scheme": "file", "path": "/ext" } }), json!("test.edit"), json!({}), json!({}), json!(false), json!(false)];
    workbench.update_in(cx, |workbench, window, cx| drop(workbench.handle_custom_editors_request("$registerCustomEditorProvider", &provider, window, cx)));
    cx.run_until_parked();
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.editors.editors.len()), 1);
    assert!(marker.exists(), "the custom editor is open");
    run(&workbench, cx, "workbench.action.closeActiveEditor");
    assert!(!marker.exists());
    std::fs::remove_dir_all(dir).unwrap();
}

/// editor.ts `whenEditorClosed`: a file still dirty when its editor closes keeps the marker until it is saved
/// (`onDidChangeDirty`), with no timer in between.
#[gpui::test]
fn the_wait_marker_waits_for_the_dirty_file_to_be_saved(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("wait-dirty", cx);
    let marker = dir.join("marker");
    std::fs::write(&marker, "").unwrap();
    open(&workbench, cx, command_line(&["--wait", "--waitMarkerFilePath", &marker.to_string_lossy(), "a.txt"], &dir));
    run(&workbench, cx, "workbench.action.splitEditor");
    workbench.update_in(cx, |workbench, window, cx| _ = workbench.execute_command("type", vec![serde_json::json!({ "text": "x" })], window, cx));
    run(&workbench, cx, "workbench.action.closeActiveEditor");
    assert_eq!(workbench.read_with(cx, |workbench, _| workbench.groups_in_grid_order().len()), 1, "a tab open in another group closes without asking");
    assert!(workbench.read_with(cx, |workbench, _| workbench.editors.model("file", &dir.join("a.txt")).unwrap().is_dirty()));
    assert!(marker.exists(), "the file is still dirty");
    run(&workbench, cx, "workbench.action.files.save");
    assert!(!marker.exists());
}

#[gpui::test]
fn the_wait_marker_is_deleted_when_the_window_closes(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("wait-window", cx);
    let marker = dir.join("marker");
    std::fs::write(&marker, "").unwrap();
    // windowsMainService.ts: a `--wait` with nothing to open waits for the window.
    open(&workbench, cx, command_line(&["--wait", "--waitMarkerFilePath", &marker.to_string_lossy()], &dir));
    assert!(marker.exists());

    run(&workbench, cx, "workbench.action.closeWindow");
    assert!(!marker.exists());
}

#[gpui::test]
fn a_missing_file_opens_untitled_and_is_created_on_save(cx: &mut TestAppContext) {
    let (dir, workbench, cx) = workbench_in("missing", cx);
    let marker = dir.join("marker");
    std::fs::write(&marker, "").unwrap();
    open(&workbench, cx, command_line(&["--wait", "--waitMarkerFilePath", &marker.to_string_lossy(), "new.txt"], &dir));
    let opened = workbench.read_with(cx, |workbench, _| {
        let editor = workbench.editors.active().unwrap();
        (editor.document().scheme.clone(), editor.document().path.clone(), editor.text_model().associated_file)
    });
    assert_eq!(opened, ("untitled".to_string(), dir.join("new.txt"), true));

    run(&workbench, cx, "workbench.action.files.save");
    assert!(dir.join("new.txt").exists());
    assert!(marker.exists(), "the saved file is still open");
    run(&workbench, cx, "workbench.action.closeActiveEditor");
    assert!(!marker.exists());
}

/// `URI.parse` is not strict: a missing scheme is `file`.
#[test]
fn folder_uris_keep_their_scheme_and_a_root_path() {
    let parsed = command_line(&["--folder-uri", "memfs:/sample", "--folder-uri", "vscode-vfs://github", "--folder-uri", "no-scheme"], Path::new("/"));
    let uris: Vec<String> = parsed.folder_uris.iter().map(|uri| uri.to_string(false)).collect();
    assert_eq!(uris, ["memfs:/sample", "vscode-vfs://github/", "file:///no-scheme"]);
}

/// extpath.test.ts 'sanitizeFilePath', and a leading `//` kept only while a test emulates Windows' UNC checks.
#[test]
fn a_command_line_path_is_sanitized() {
    let sanitized = |candidate: &str, cwd: &str| super::sanitize_file_path(Path::new(candidate), Path::new(cwd)).into_os_string().into_string().unwrap();
    #[cfg(windows)]
    let cases = [
        (".", r"C:\the\cwd", r"C:\the\cwd"),
        ("", r"C:\the\cwd", r"C:\the\cwd"),
        ("C:", r"C:\the\cwd", r"C:\"),
        (r"C:\", r"C:\the\cwd", r"C:\"),
        (r"C:\\", r"C:\the\cwd", r"C:\"),
        (r"C:\folder\my.txt", r"C:\the\cwd", r"C:\folder\my.txt"),
        (r"C:\folder\my", r"C:\the\cwd", r"C:\folder\my"),
        (r"C:\folder\..\my", r"C:\the\cwd", r"C:\my"),
        (r"C:\folder\my\", r"C:\the\cwd", r"C:\folder\my"),
        (r"C:\folder\my\\\", r"C:\the\cwd", r"C:\folder\my"),
        ("my.txt", r"C:\the\cwd", r"C:\the\cwd\my.txt"),
        (r"my.txt\", r"C:\the\cwd", r"C:\the\cwd\my.txt"),
        (r"\\localhost\folder\my", r"C:\the\cwd", r"\\localhost\folder\my"),
        (r"\\localhost\folder\my\", r"C:\the\cwd", r"\\localhost\folder\my"),
        (r"\folder\my\", r"C:\the\cwd", r"\folder\my"),
    ];
    #[cfg(not(windows))]
    let cases = [
        (".", "/the/cwd", "/the/cwd"),
        ("", "/the/cwd", "/the/cwd"),
        ("/", "/the/cwd", "/"),
        ("/folder/my.txt", "/the/cwd", "/folder/my.txt"),
        ("/folder/my", "/the/cwd", "/folder/my"),
        ("/folder/../my", "/the/cwd", "/my"),
        ("/folder/my/", "/the/cwd", "/folder/my"),
        ("/folder/my///", "/the/cwd", "/folder/my"),
        ("my.txt", "/the/cwd", "/the/cwd/my.txt"),
        ("my.txt/", "/the/cwd", "/the/cwd/my.txt"),
        ("//host/share/./a/", "/", "/host/share/a"),
        ("/..", "/", "/"),
    ];
    for (candidate, cwd, expected) in cases {
        assert_eq!(sanitized(candidate, cwd), expected, "{candidate:?} in {cwd:?}");
    }
    #[cfg(not(windows))]
    {
        files::unc::restrict_unc_access_on_this_thread(Some(&[]));
        let unc = sanitized("//host/share/./a/", "/");
        files::unc::restrict_unc_access_on_this_thread(None);
        assert_eq!(unc, "//host/share/a");
    }
}

/// `doResolveFilePath` sanitizes a command line path before the disk check, so a file to create has its sanitized path.
#[test]
fn a_command_line_file_to_create_is_sanitized() {
    let cwd = std::env::temp_dir().join(format!("rscode-cli-create-{}", std::process::id()));
    let paths = ["new/../n.txt", "n.txt/"].map(|arg| command_line(&[arg], &cwd).files.open[0].path.clone().into_os_string());
    assert_eq!(paths, [cwd.join("n.txt").into_os_string(), cwd.join("n.txt").into_os_string()]);
}
