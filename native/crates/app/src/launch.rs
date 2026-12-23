//! launchMainService.ts and main.ts `claimInstance`: the first instance listens on a Unix socket scoped to the user data directory
//! (on Windows the pipe `\\.\pipe\<hash>-<version>-main-sock`); a later start with the same user data hands its
//! arguments and working directory to it and exits.

use std::io::{BufRead, BufReader, Write};
#[cfg(unix)]
use std::os::unix::net::{UnixListener as Listener, UnixStream as Stream};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(windows)]
use exthost::pipe::{Listener, Stream};
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::App;
use serde_json::{Value, json};

/// What a second instance sends: its command line, working directory and whether a terminal's `code` started it
/// (`isLaunchedFromCli` of its `userEnv`), with the connection to answer it on, or a `--status` request answered with the
/// main process diagnostics (main.ts asks the `diagnostics` channel of the same socket).
pub enum Launch {
    Open { args: Vec<String>, cwd: PathBuf, launched_from_cli: bool, answer: Answer },
    Status(futures::channel::oneshot::Sender<crate::diagnostics::MainDiagnostics>),
}

/// The connection to a second instance, which a `--wait` keeps open until its files closed: launchMainService.ts
/// `startOpenWindow` resolves only then. The second instance takes the first answer and, with `--wait`, the one after
/// `taken`; a connection that ends without that one tells it that this app crashed.
#[derive(Clone)]
pub(crate) struct Answer(Arc<Stream>);

impl Answer {
    pub fn taken(&self) {
        let _ = writeln!(&*self.0, "{TAKEN}");
    }

    pub fn refused(&self) {
        let _ = writeln!(&*self.0, "{REFUSED}");
    }

    pub fn completed(&self) {
        let _ = writeln!(&*self.0, "{COMPLETED}");
    }

    #[cfg(test)]
    pub fn pair() -> (Answer, Stream) {
        let (app, instance) = Stream::pair().unwrap();
        (Answer(Arc::new(app)), instance)
    }
}

/// environmentMainService.ts `mainIPCHandle`: ipc.net.ts `createStaticIPCHandle(userDataPath, 'main', version)`.
pub fn socket_path(user_data: &Path) -> PathBuf {
    if cfg!(windows) {
        return windows_pipe_name(user_data, &crate::VERSION);
    }
    let runtime = if cfg!(target_os = "linux") && std::env::var_os("VSCODE_PORTABLE").is_none_or(|value| value.is_empty()) {
        std::env::var_os("XDG_RUNTIME_DIR").filter(|dir| !dir.is_empty()).map(PathBuf::from)
    } else {
        None
    };
    unix_socket_path(user_data, &crate::VERSION, runtime.as_deref())
}

fn unix_socket_path(user_data: &Path, version: &str, runtime: Option<&Path>) -> PathBuf {
    let name = unix_socket_name(version);
    match runtime {
        Some(dir) => dir.join(format!("vscode-{}-{name}", socket_scope(user_data))),
        None => user_data.join(name),
    }
}

/// `createStaticIPCHandle` off Windows: `${version.substr(0, 4)}-main.sock`, so a long version never lengthens the path.
fn unix_socket_name(version: &str) -> String {
    let short: String = version.chars().take(4).collect();
    match version.split_once('-') {
        Some((_, quality)) => format!("{short}-{quality}-main.sock"),
        None => format!("{short}-main.sock"),
    }
}

/// ipc.net.ts `validateIPCHandleLength`: the longest socket path `sockaddr_un` holds (103 bytes on macOS, 107 on Linux).
fn handle_too_long(socket: &Path) -> bool {
    let limit = if cfg!(target_os = "macos") { 103 } else { 107 };
    !cfg!(windows) && socket.as_os_str().len() > limit
}

/// The first eight hex digits of the user data path's SHA-256, as in ipc.net.ts.
fn socket_scope(user_data: &Path) -> String {
    use sha2::Digest;
    #[cfg(unix)]
    let digest = sha2::Sha256::digest(user_data.as_os_str().as_encoded_bytes());
    #[cfg(windows)]
    let digest = sha2::Sha256::digest(user_data.to_string_lossy().as_bytes());
    digest[..4].iter().map(|byte| format!("{byte:02x}")).collect()
}

fn windows_pipe_name(user_data: &Path, version: &str) -> PathBuf {
    let scope = socket_scope(user_data);
    PathBuf::from(format!(r"\\.\pipe\{scope}-{version}-main-sock"))
}

/// A second instance: whether the running one took the arguments or refused them; with the marker of a `--wait`, whether that
/// wait completed (false when the running one crashed meanwhile). None when no instance listens (a stale socket is removed then, as main.ts does on `ECONNREFUSED`) or it quit
/// before it answered.
pub fn send_to_running_instance(socket: &Path, args: &[String], cwd: &Path, wait_marker: Option<&Path>) -> Option<bool> {
    let Ok(mut stream) = Stream::connect(socket) else {
        #[cfg(unix)]
        let _ = std::fs::remove_file(socket);
        return None;
    };
    // main.ts `windowsAllowSetForegroundWindow`: the running instance may bring its window to the front.
    #[cfg(windows)]
    if let Ok(pid) = stream.server_process_id() {
        // SAFETY: takes a process id; no pointers pass.
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid) };
    }
    let app = server_process_id(&stream);
    let launched_from_cli = std::env::var("VSCODE_CLI").is_ok_and(|cli| cli == "1");
    let message = json!({ "args": args, "cwd": cwd, "launchedFromCli": launched_from_cli });
    writeln!(stream, "{message}").ok()?;
    let mut answer = String::new();
    let mut reader = BufReader::new(stream);
    if reader.read_line(&mut answer).ok()? == 0 {
        return None;
    }
    let mut opened = answer.trim_end() != REFUSED;
    if let Some(marker) = wait_marker.filter(|_| opened && answer.trim_end() != COMPLETED) {
        // `open` started this process as an app: no Dock icon while it waits.
        #[cfg(target_os = "macos")]
        if let Some(mtm) = objc2::MainThreadMarker::new() {
            objc2_app_kit::NSApplication::sharedApplication(mtm).setActivationPolicy(objc2_app_kit::NSApplicationActivationPolicy::Prohibited);
        }
        if answer.trim_end() == TAKEN {
            answer.clear();
            let _ = reader.read_line(&mut answer);
            opened = answer.trim_end() == COMPLETED;
        } else {
            // A running app from before `TAKEN`, as after an update (the socket is shared by all of 1.15x), answers `ok` and
            // closes the connection at once. It deletes the marker once the files closed. A marker on a UNC host is not looked
            // at, as the host may not be allowed: the CLI sees it go, and this process ends with that app.
            let on_unc_host = files::unc::unc_access_error(&marker.to_string_lossy(), &[]).is_some();
            while (on_unc_host || marker.exists()) && listens(&Stream::connect(socket), app) {
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
            // Its Quit command deletes its markers, so one it left is from a crash or, on macOS, a quit from the Dock.
            opened = on_unc_host || !marker.exists();
        }
    }
    Some(opened)
}

/// Whether the process `app` listens on the socket that `connection` was made to: another one there started after it
/// exited. One whose pipe stays busy on Windows still runs.
fn listens(connection: &std::io::Result<Stream>, app: Option<u32>) -> bool {
    match connection {
        Ok(stream) => app.is_none() || server_process_id(stream).is_none_or(|server| Some(server) == app),
        Err(error) => error.kind() == std::io::ErrorKind::TimedOut,
    }
}

/// The process that listens on the socket `stream` connected to; None when the system does not tell.
fn server_process_id(stream: &Stream) -> Option<u32> {
    #[cfg(windows)]
    return stream.server_process_id().ok();
    #[cfg(target_os = "macos")]
    {
        let mut pid: libc::pid_t = 0;
        let mut length = size_of_val(&pid) as libc::socklen_t;
        // SAFETY: the descriptor is open while `stream` lives; the call writes at most `length` bytes, the size of `pid`, an
        // integer that any bytes are valid for.
        let result = unsafe { libc::getsockopt(std::os::fd::AsRawFd::as_raw_fd(stream), libc::SOL_LOCAL, libc::LOCAL_PEERPID, (&raw mut pid).cast(), &mut length) };
        (result == 0 && length as usize == size_of_val(&pid)).then_some(pid as u32)
    }
    #[cfg(target_os = "linux")]
    {
        let mut peer = libc::ucred { pid: 0, uid: 0, gid: 0 };
        let mut length = size_of_val(&peer) as libc::socklen_t;
        // SAFETY: the descriptor is open while `stream` lives; the call writes at most `length` bytes, the size of `peer`, three
        // integers that any bytes are valid for.
        let result = unsafe { libc::getsockopt(std::os::fd::AsRawFd::as_raw_fd(stream), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut peer).cast(), &mut length) };
        (result == 0 && length as usize == size_of_val(&peer)).then_some(peer.pid as u32)
    }
}

/// The answer to a launch that opens; a `--wait` keeps the connection after it.
const TAKEN: &str = "taken";

/// The answer after `TAKEN` once the wait completed.
const COMPLETED: &str = "completed";

/// The answer to a launch that opens nothing.
const REFUSED: &str = "refused";

/// `diagnosticsMainService.getMainDiagnostics` of the instance listening on `socket`; None when none listens.
pub fn request_main_diagnostics(socket: &Path) -> Option<crate::diagnostics::MainDiagnostics> {
    let mut stream = Stream::connect(socket).ok()?;
    writeln!(stream, "{}", json!({ "status": true })).ok()?;
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer).ok()?;
    serde_json::from_str(&answer).ok()
}

/// The first instance: each second instance's launch.
pub fn listen(socket: &Path) -> Option<UnboundedReceiver<Launch>> {
    if handle_too_long(socket) {
        eprintln!("[launch] the main socket path is longer than a unix socket allows, try a shorter --user-data-dir: {}", socket.display());
    }
    #[cfg_attr(unix, expect(unused_mut, reason = "accept takes &mut on Windows"))]
    let mut listener = Listener::bind(socket).inspect_err(|error| eprintln!("[launch] listening on {}: {error}", socket.display())).ok()?;
    let (sender, receiver) = unbounded();
    std::thread::Builder::new()
        .name("launch".into())
        .spawn(move || {
            loop {
                #[cfg(unix)]
                let accepted = listener.accept().map(|(stream, _)| stream);
                #[cfg(windows)]
                let accepted = listener.accept(None);
                let Ok(stream) = accepted else { continue };
                let mut line = String::new();
                let mut reader = BufReader::new(&stream);
                if reader.read_line(&mut line).is_err() {
                    continue;
                }
                let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
                if message["status"] == true {
                    let (reply, answer) = futures::channel::oneshot::channel();
                    if sender.unbounded_send(Launch::Status(reply)).is_err() {
                        return;
                    }
                    if let Ok(diagnostics) = futures::executor::block_on(answer) {
                        let _ = writeln!(&stream, "{}", json!(diagnostics));
                    }
                    continue;
                }
                let args = message["args"].as_array().into_iter().flatten().filter_map(|arg| arg.as_str().map(str::to_owned)).collect();
                let cwd = PathBuf::from(message["cwd"].as_str().unwrap_or_default());
                let launched_from_cli = message["launchedFromCli"] == true;
                if sender.unbounded_send(Launch::Open { args, cwd, launched_from_cli, answer: Answer(Arc::new(stream)) }).is_err() {
                    return;
                }
            }
        })
        .expect("spawn the launch thread");
    Some(receiver)
}

/// Opens each launch until the app quits.
pub fn handle_launches(mut launches: UnboundedReceiver<Launch>, cx: &mut App) {
    cx.spawn(async move |cx| {
        while let Some(launch) = launches.next().await {
            let _ = cx.update(|cx| match launch {
                Launch::Open { args, cwd, launched_from_cli, answer } => match crate::workbench::host::start_open_window(args, cwd, false, launched_from_cli, Some(answer.clone()), cx) {
                    true => answer.taken(),
                    false => answer.refused(),
                },
                Launch::Status(reply) => drop(reply.send(main_diagnostics(cx))),
            });
        }
    })
    .detach();
}

/// `getMainDiagnostics`: the open windows with their titles and folders, and the extension hosts by name.
fn main_diagnostics(cx: &mut App) -> crate::diagnostics::MainDiagnostics {
    let main_pid = std::process::id();
    let mut windows = Vec::new();
    for handle in cx.windows().into_iter().filter_map(|handle| handle.downcast::<crate::workbench::Workbench>()) {
        let _ = handle.update(cx, |workbench, _, _| {
            let folders = workbench.workspace().map(|workspace| workspace.folders.iter().map(Into::into).collect()).unwrap_or_default();
            windows.push(crate::diagnostics::WindowDiagnostics { id: handle.window_id().as_u64(), pid: main_pid, title: workbench.window_title(), folders });
        });
    }
    // utilityProcess.ts names a window's host `extension-host [<window id>]`; the port does not keep the host's pid
    // per window, so the hosts are numbered in start (pid) order.
    let hosts = crate::ps::list_processes(main_pid, 0.).map(|root| root.children).unwrap_or_default();
    let pid_to_names = hosts.iter().filter(|child| child.cmd.contains("bootstrap-exthost.js")).enumerate().map(|(index, host)| (host.pid, format!("extension-host [{}]", index + 1))).collect();
    let screen_reader = crate::workbench::accessibility::screen_reader_running();
    crate::diagnostics::MainDiagnostics { main_pid, main_arguments: std::env::args().skip(1).collect(), windows, pid_to_names, screen_reader }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_windows_pipe_is_named_from_the_user_data_hash_as_create_static_ipc_handle() {
        // Node: createHash('sha256').update('C:\\Users\\Ann\\AppData\\Roaming\\RSCode').digest('hex').substr(0, 8)
        let name = windows_pipe_name(Path::new(r"C:\Users\Ann\AppData\Roaming\RSCode"), "1.147.0");
        assert_eq!(name, PathBuf::from(r"\\.\pipe\bce52311-1.147.0-main-sock"));
    }

    #[test]
    fn the_unix_socket_name_keeps_four_characters_of_the_version_as_create_static_ipc_handle() {
        assert_eq!(unix_socket_name("1.151.0"), "1.15-main.sock");
        assert_eq!(unix_socket_name("1.151.0-insider"), "1.15-insider-main.sock");
        assert_eq!(unix_socket_name("1.9"), "1.9-main.sock");
    }

    #[test]
    fn runtime_sockets_fit_long_user_paths_and_distinguish_profiles() {
        let runtime = Path::new("/run/user/1000");
        let profile = PathBuf::from(format!("/profile/{}", "a".repeat(120)));
        let socket = unix_socket_path(&profile, "1.151.0", Some(runtime));
        assert_eq!(socket.parent(), Some(runtime));
        assert!(socket.as_os_str().len() < 107);
        assert_ne!(socket, unix_socket_path(&profile.join("other"), "1.151.0", Some(runtime)));
        assert_eq!(unix_socket_path(&profile, "1.151.0", None), profile.join("1.15-main.sock"));
    }

    #[cfg(unix)]
    #[test]
    fn runtime_socket_scope_uses_the_original_profile_path_bytes() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let profile = |byte: &'static [u8]| Path::new(OsStr::from_bytes(byte));
        assert_ne!(socket_scope(profile(&[0xfe])), socket_scope(profile(&[0xff])));
    }

    #[test]
    #[cfg(unix)]
    fn a_socket_path_over_the_sockaddr_limit_is_reported() {
        assert!(!handle_too_long(Path::new("/tmp/1.15-main.sock")));
        assert!(handle_too_long(&PathBuf::from(format!("/{}/1.15-main.sock", "a".repeat(120)))));
    }

    #[test]
    fn a_second_instance_hands_its_arguments_to_the_first() {
        let dir = std::env::temp_dir().join(format!("rscode-launch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = socket_path(&dir);
        assert_eq!(send_to_running_instance(&socket, &[], &dir, None), None, "nothing listens yet");
        #[cfg(unix)]
        {
            std::fs::write(&socket, "").unwrap();
            assert_eq!(send_to_running_instance(&socket, &[], &dir, None), None);
            assert!(!socket.exists(), "a stale socket file is removed");
        }
        let mut launches = listen(&socket).unwrap();
        let args = vec!["rscode".to_owned(), "folder".to_owned()];
        // The app's answer reaches the second instance; without one (it quit first) that instance starts on its own.
        for answer in [Some(true), Some(false), None] {
            let second = std::thread::spawn({
                let (socket, args) = (socket.clone(), args.clone());
                move || send_to_running_instance(&socket, &args, Path::new("/tmp"), None)
            });
            let Some(Launch::Open { args: sent, cwd, answer: connection, .. }) = futures::executor::block_on(launches.next()) else { panic!("an open launch") };
            assert_eq!((sent, cwd), (args.clone(), PathBuf::from("/tmp")));
            match answer {
                Some(true) => connection.taken(),
                Some(false) => connection.refused(),
                None => {}
            }
            drop(connection);
            assert_eq!(second.join().unwrap(), answer);
        }
        let request = std::thread::spawn({
            let socket = socket.clone();
            move || request_main_diagnostics(&socket)
        });
        let Some(Launch::Status(reply)) = futures::executor::block_on(launches.next()) else { panic!("a status request") };
        reply.send(crate::diagnostics::MainDiagnostics { main_pid: 7, ..Default::default() }).unwrap();
        assert_eq!(request.join().unwrap().map(|info| info.main_pid), Some(7));
        #[cfg(unix)]
        std::fs::remove_file(&socket).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_wait_ends_with_its_completion_a_refusal_or_the_end_of_the_app() {
        let dir = std::env::temp_dir().join(format!("rscode-launches-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = socket_path(&dir);
        let mut launches = listen(&socket).unwrap();
        let mut start = |name: &str| {
            let (socket, args) = (socket.clone(), [name.to_owned()]);
            let instance = std::thread::spawn(move || send_to_running_instance(&socket, &args, Path::new("/tmp"), Some(Path::new("/tmp"))));
            let Some(Launch::Open { args, answer, .. }) = futures::executor::block_on(launches.next()) else { panic!("an open launch") };
            assert_eq!(args, [name], "read while the others wait");
            (instance, answer)
        };
        let cases = [("completed\n", true), ("refused\n", false), ("", false), ("compl", false)];
        let waiting = cases.map(|(last, completes)| {
            let (instance, answer) = start(last);
            answer.taken();
            (last, completes, instance, answer)
        });
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(waiting.iter().all(|(.., instance, _)| !instance.is_finished()));
        for (last, completes, instance, answer) in waiting {
            write!(&*answer.0, "{last}").unwrap();
            drop(answer);
            assert_eq!(instance.join().unwrap(), Some(completes), "{last:?} after `taken`");
        }
        for (first, completes) in [("completed\n", true), ("refused\n", false)] {
            let (instance, answer) = start(first);
            write!(&*answer.0, "{first}").unwrap();
            answer.taken();
            assert_eq!(instance.join().unwrap(), Some(completes), "{first:?} ends it while its connection is open");
        }
        #[cfg(unix)]
        std::fs::remove_file(&socket).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Releases up to 1.151.0.5 answer `ok` and close the connection once they read a launch.
    #[test]
    fn a_wait_on_an_older_running_app_ends_with_its_marker() {
        let dir = std::env::temp_dir().join(format!("rscode-older-launch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (socket, marker) = (socket_path(&dir), dir.join("marker"));
        std::fs::write(&marker, "").unwrap();
        let mut launches = listen(&socket).unwrap();
        let instance = std::thread::spawn({
            let (socket, marker) = (socket.clone(), marker.clone());
            move || {
                let taken = send_to_running_instance(&socket, &[], Path::new("/tmp"), Some(&marker));
                (taken, marker.exists())
            }
        });
        let Some(Launch::Open { answer, .. }) = futures::executor::block_on(launches.next()) else { panic!("an open launch") };
        writeln!(&*answer.0, "ok").unwrap();
        drop(answer);
        std::thread::sleep(std::time::Duration::from_millis(300));
        std::fs::remove_file(&marker).unwrap();
        assert_eq!(instance.join().unwrap(), (Some(true), false), "it waits until the older app deletes the marker");
        #[cfg(unix)]
        std::fs::remove_file(&socket).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_wait_on_an_older_running_app_ends_when_that_app_exits() {
        let dir = std::env::temp_dir().join(format!("rscode-older-exit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (socket, marker) = (socket_path(&dir), dir.join("marker"));
        // `//var/...` is on UNC host `var` to the check: that it is missing is not seen.
        let on_unc_host = PathBuf::from(format!("/{}", dir.join("missing").display()));
        std::fs::write(&marker, "").unwrap();
        for (marker, completes) in [(&marker, false), (&on_unc_host, true)] {
            let app = Listener::bind(&socket).unwrap();
            let instance = std::thread::spawn({
                let (socket, marker) = (socket.clone(), marker.clone());
                move || send_to_running_instance(&socket, &[], Path::new("/tmp"), Some(&marker))
            });
            let (mut launch, _) = app.accept().unwrap();
            BufReader::new(&launch).read_line(&mut String::new()).unwrap();
            writeln!(launch, "ok").unwrap();
            drop(launch);
            std::thread::sleep(std::time::Duration::from_millis(300));
            assert!(!instance.is_finished(), "the app still runs: {}", marker.display());
            drop(app);
            assert_eq!(instance.join().unwrap(), Some(completes), "an app that quits deletes its markers first: {}", marker.display());
            std::fs::remove_file(&socket).unwrap();
        }
        assert!(marker.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_app_that_took_the_place_of_the_older_one_is_not_waited_on() {
        let dir = std::env::temp_dir().join(format!("rscode-older-replaced-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = socket_path(&dir);
        let _launches = listen(&socket).unwrap();
        let connection = Stream::connect(&socket);
        let app = server_process_id(connection.as_ref().unwrap());
        assert_eq!(app, Some(std::process::id()));
        assert!(listens(&connection, app));
        assert!(!listens(&connection, Some(std::process::id() + 1)), "another process listens");
        #[cfg(unix)]
        std::fs::remove_file(&socket).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_app_whose_pipe_is_busy_still_listens() {
        use std::io::ErrorKind;
        assert!(listens(&Err(ErrorKind::TimedOut.into()), Some(1)));
        for gone in [ErrorKind::NotFound, ErrorKind::ConnectionRefused] {
            assert!(!listens(&Err(gone.into()), Some(1)));
        }
        // ERROR_SEM_TIMEOUT, as `WaitNamedPipeW` fails.
        #[cfg(windows)]
        assert!(listens(&Err(std::io::Error::from_raw_os_error(121)), Some(1)));
    }

    /// diagnosticsMainService.ts `getMainDiagnostics`: each window with its title and folders.
    #[gpui::test]
    fn the_main_diagnostics_list_each_window_with_its_folders(cx: &mut gpui::TestAppContext) {
        let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
        let theme = crate::theme::load_theme(&[exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap()], "Dark Modern").unwrap();
        let folder = std::env::temp_dir().join(format!("rscode-launch-diagnostics-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let workspace = config::workspace::Workspace::folder(folder.clone());
        let (workbench, cx) = cx.add_window_view(|_, cx| crate::workbench::Workbench::new(theme, app_root.clone(), Some(workspace), crate::languages::Languages::new(&[]), crate::default_settings(), crate::host_sync::HostSync::new(std::sync::mpsc::channel().0), cx));
        let title = workbench.read_with(cx, |workbench, _| workbench.window_title());
        let windows: Vec<_> = cx.cx.update(main_diagnostics).windows.into_iter().map(|window| (window.pid, window.title, window.folders)).collect();
        assert_eq!(windows, [(std::process::id(), title, vec![crate::diagnostics::DiagnosticsFolder::Local(folder.clone())])]);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
