//! One OpenPad++ for everything: opening files from the command line hands them to
//! the app that is running already.

use std::{
    fs::{File, TryLockError},
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use interprocess::local_socket::{
    GenericFilePath, GenericNamespaced, ListenerOptions, Name, Stream, prelude::*,
};

use crate::cli::Request;

/// Proof that this is the one app that is running. Ends with the process,
/// however that comes about.
pub struct Claim {
    _lock: Option<File>,
}

/// Something another process asked for.
pub struct Incoming {
    pub request: Request,
    /// To be dropped once everything that was asked for is done.
    pub done: Done,
}

/// Tells the process that is waiting that its files are closed.
pub struct Done(Option<Stream>);

#[cfg(test)]
impl Done {
    pub fn to_nobody() -> Self {
        Self(None)
    }
}

impl Drop for Done {
    fn drop(&mut self) {
        if let Some(mut stream) = self.0.take() {
            let _ = stream.write_all(b"done\n");
        }
    }
}

/// Takes the place of the one app that is running, unless another one has it.
pub fn claim(folder: &Path) -> Option<Claim> {
    let open = || {
        std::fs::create_dir_all(folder)?;
        File::create(folder.join("instance.lock"))
    };
    let Ok(file) = open() else {
        return Some(Claim { _lock: None });
    };
    match file.try_lock() {
        Ok(()) => Some(Claim { _lock: Some(file) }),
        Err(TryLockError::WouldBlock) => None,
        // Some network drives know no locks. Better twice than not at all.
        Err(TryLockError::Error(_)) => Some(Claim { _lock: None }),
    }
}

fn socket_path(folder: &Path) -> PathBuf {
    let path = folder.join("instance.sock");
    // Systems allow only about a hundred bytes.
    if path.as_os_str().len() < 100 {
        return path;
    }
    std::env::temp_dir().join(format!("openpad-{:016x}.sock", number_for(folder)))
}

/// A number that is always the same for the same folder.
fn number_for(folder: &Path) -> u64 {
    folder
        .to_string_lossy()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
}

fn name(folder: &Path) -> io::Result<Name<'static>> {
    if cfg!(windows) {
        let name = format!("openpad-{:016x}", number_for(folder));
        name.to_ns_name::<GenericNamespaced>()
    } else {
        socket_path(folder).to_fs_name::<GenericFilePath>()
    }
}

/// Listens for other processes. What they ask for comes out of the receiver.
pub fn listen(folder: &Path, _: &Claim) -> io::Result<UnboundedReceiver<Incoming>> {
    // Left behind by one that did not get to clean up. Whoever has the claim
    // is the only one that listens.
    if !cfg!(windows) {
        let _ = std::fs::remove_file(socket_path(folder));
    }
    let listener = ListenerOptions::new().name(name(folder)?).create_sync()?;
    let (sender, receiver) = unbounded();
    std::thread::Builder::new()
        .name("instance".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let sender = sender.clone();
                // Whoever says nothing must not keep others waiting.
                let _ = std::thread::Builder::new()
                    .name("request".into())
                    .spawn(move || answer(stream, &sender));
            }
        })?;
    Ok(receiver)
}

fn answer(stream: Stream, sender: &UnboundedSender<Incoming>) {
    let mut line = String::new();
    let mut reader = BufReader::new(stream);
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let Ok(request) = serde_json::from_str(&line) else {
        return;
    };
    let mut stream = reader.into_inner();
    if stream.write_all(b"ok\n").is_err() {
        return;
    }
    let _ = sender.unbounded_send(Incoming {
        request,
        done: Done(Some(stream)),
    });
}

/// Hands a request to the app that is running. Waits for the files to be closed
/// again if that is part of it. Says whether someone took it.
pub fn hand_over(folder: &Path, request: &Request) -> io::Result<()> {
    let mut stream = Stream::connect(name(folder)?)?;
    let mut line = serde_json::to_string(request).map_err(io::Error::other)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    let mut answers = BufReader::new(stream).lines();
    match answers.next() {
        Some(Ok(answer)) if answer == "ok" => {}
        _ => return Err(io::Error::other("OpenPad++ did not answer")),
    }
    if request.waits {
        match answers.next() {
            Some(Ok(answer)) if answer == "done" => {}
            _ => return Err(io::Error::other("OpenPad++ was closed in the meantime")),
        }
    }
    Ok(())
}

/// The same, giving an app that is just starting some time.
pub fn hand_over_soon(folder: &Path, request: &Request, patience: Duration) -> io::Result<()> {
    let start = Instant::now();
    loop {
        match hand_over(folder, request) {
            Err(error)
                if start.elapsed() < patience
                    && matches!(
                        error.kind(),
                        io::ErrorKind::NotFound
                            | io::ErrorKind::ConnectionRefused
                            | io::ErrorKind::WouldBlock
                    ) =>
            {
                std::thread::sleep(Duration::from_millis(60));
            }
            result => return result,
        }
    }
}

/// Starts the app on its own, so that the terminal is free again.
pub fn launch() -> io::Result<()> {
    // Behind a link there is nothing around it that makes it an app.
    let program = openpad_core::storage::real_path(&std::env::current_exe()?)?;
    let bundle = program
        .ancestors()
        .find(|above| above.extension().is_some_and(|ending| ending == "app"));
    let mut command = match bundle.filter(|_| cfg!(target_os = "macos")) {
        // The system knows best how to start an app.
        Some(bundle) => {
            let mut command = Command::new("/usr/bin/open");
            command.arg("-a").arg(bundle);
            command
        }
        None => {
            let mut command = Command::new(&program);
            command.arg("--foreground");
            command
        }
    };
    command
        .env_remove(crate::IN_TERMINAL)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Interrupting something else in the terminal is not meant for it.
        command.process_group(0);
    }
    command.spawn().map(drop)
}

// ----- the command for terminals ---------------------------------------------------

/// Where terminals look for commands.
#[cfg(unix)]
const COMMAND: &str = "/usr/local/bin/openpad";

/// Makes `openpad` work in a terminal. Blocks while it asks for a password.
#[cfg(unix)]
pub fn install_command() -> Result<String, String> {
    let explain = |error: io::Error| openpad_core::storage::explain(&error);
    let program = std::env::current_exe().and_then(|program| program.canonicalize());
    let program = program.map_err(explain)?;
    // Where the system runs an app that was never moved out of its download.
    if program
        .components()
        .any(|part| part.as_os_str() == "AppTranslocation")
    {
        return Err(
            "Move OpenPad++ to the Applications folder first, and open it from there".to_owned(),
        );
    }
    let place = Path::new(COMMAND);
    match link_command(&program, place) {
        Ok(()) => {}
        Err(LinkError::Taken) => {
            return Err(format!(
                "{COMMAND} is another program, so it was left alone"
            ));
        }
        Err(LinkError::Failed(error))
            if error.kind() == io::ErrorKind::PermissionDenied && cfg!(target_os = "macos") =>
        {
            link_command_as_administrator(&program)?;
        }
        Err(LinkError::Failed(error)) => return Err(explain(error)),
    }
    Ok("You can use “openpad” in the Terminal now".to_owned())
}

#[cfg(not(unix))]
pub fn install_command() -> Result<String, String> {
    Err("This is for macOS and Linux only".to_owned())
}

#[cfg(unix)]
#[derive(Debug)]
enum LinkError {
    /// Something that is not ours has the name.
    Taken,
    Failed(io::Error),
}

#[cfg(unix)]
fn link_command(program: &Path, place: &Path) -> Result<(), LinkError> {
    match std::fs::symlink_metadata(place) {
        Ok(there) if !there.is_symlink() => return Err(LinkError::Taken),
        Ok(_) => {
            let target = std::fs::read_link(place).map_err(LinkError::Failed)?;
            if target == program {
                return Ok(());
            }
            // One from before the app was moved may go, but nothing else.
            if target.file_name() != program.file_name() {
                return Err(LinkError::Taken);
            }
            std::fs::remove_file(place).map_err(LinkError::Failed)?;
        }
        Err(_) => {
            if let Some(folder) = place.parent() {
                std::fs::create_dir_all(folder).map_err(LinkError::Failed)?;
            }
        }
    }
    std::os::unix::fs::symlink(program, place).map_err(LinkError::Failed)
}

/// Has the system ask for a password, and makes the link with it.
#[cfg(unix)]
fn link_command_as_administrator(program: &Path) -> Result<(), String> {
    const SCRIPT: [&str; 4] = [
        "on run arguments",
        "set target to quoted form of item 1 of arguments",
        "do shell script \"mkdir -p /usr/local/bin && ln -sfn \" & target & \
         \" /usr/local/bin/openpad\" with administrator privileges",
        "end run",
    ];
    let mut command = Command::new("/usr/bin/osascript");
    for line in SCRIPT {
        command.arg("-e").arg(line);
    }
    let output = command.arg(program).output();
    let output = output.map_err(|error| openpad_core::storage::explain(&error))?;
    if output.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    Err(if said.contains("-128") {
        "The command was not installed".to_owned()
    } else {
        format!("The command could not be installed: {}", said.trim())
    })
}

#[cfg(test)]
mod tests {
    use futures::StreamExt;

    use super::*;
    use crate::cli::Target;

    #[test]
    fn only_one_at_a_time() {
        let folder = tempfile::tempdir().unwrap();
        let first = claim(folder.path()).unwrap();
        assert!(claim(folder.path()).is_none());
        drop(first);
        assert!(claim(folder.path()).is_some());
    }

    #[test]
    fn requests_arrive_and_waiting_ends() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let request = Request {
            targets: vec![Target {
                path: "/tmp/ä b.txt".into(),
                place: Some((3, 4)),
            }],
            waits: true,
            ..Request::default()
        };
        assert!(hand_over(folder, &request).is_err());
        let claim = claim(folder).unwrap();
        let mut receiver = listen(folder, &claim).unwrap();
        std::thread::scope(|scope| {
            // One that connects and never says anything is no obstacle.
            let _silent = Stream::connect(name(folder).unwrap()).unwrap();
            let asking = scope.spawn(|| hand_over(folder, &request));
            let incoming = futures::executor::block_on(receiver.next()).unwrap();
            assert_eq!(incoming.request, request);
            std::thread::sleep(Duration::from_millis(50));
            assert!(!asking.is_finished());
            drop(incoming.done);
            asking.join().unwrap().unwrap();
        });
    }

    #[cfg(unix)]
    #[test]
    fn the_command_takes_nobody_elses_place() {
        let folder = tempfile::tempdir().unwrap();
        let at = |name: &str| folder.path().join(name);
        let (old, new, place) = (at("old/openpad"), at("new/openpad"), at("bin/openpad"));
        link_command(&old, &place).unwrap();
        assert_eq!(std::fs::read_link(&place).unwrap(), old);
        link_command(&new, &place).unwrap();
        link_command(&new, &place).unwrap();
        assert_eq!(std::fs::read_link(&place).unwrap(), new);

        std::fs::remove_file(&place).unwrap();
        std::os::unix::fs::symlink(at("other"), &place).unwrap();
        assert!(matches!(link_command(&new, &place), Err(LinkError::Taken)));
        std::fs::remove_file(&place).unwrap();
        std::fs::write(&place, "a program").unwrap();
        assert!(matches!(link_command(&new, &place), Err(LinkError::Taken)));
        assert_eq!(std::fs::read_to_string(&place).unwrap(), "a program");
    }

    #[test]
    fn long_folders_get_a_short_name() {
        let long = PathBuf::from(format!("/{}", "x".repeat(300)));
        assert!(socket_path(&long).as_os_str().len() < 108);
        assert_eq!(number_for(&long), number_for(&long));
        assert_ne!(number_for(&long), number_for(Path::new("/x")));
    }
}
