//! Windows ConPTY with an owned job. No console window is created.
use std::os::windows::process::ExitStatusExt;
use std::{
    ffi::{OsStr, c_void},
    io,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    process::ExitStatus,
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
};
use windows_sys::Win32::{
    Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Security::SECURITY_ATTRIBUTES,
    Storage::FileSystem::{ReadFile, WriteFile},
    System::{
        Console::{COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole},
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject, TerminateJobObject,
        },
        Pipes::CreatePipe,
        Threading::{
            CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
            DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess,
            InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, ResumeThread,
            STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute, WaitForSingleObject,
        },
    },
};

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain([0]).collect()
}
fn last() -> io::Error {
    io::Error::last_os_error()
}
fn check(ok: i32) -> io::Result<()> {
    if ok == 0 { Err(last()) } else { Ok(()) }
}
fn handle(raw: HANDLE) -> io::Result<OwnedHandle> {
    if raw.is_null() {
        Err(last())
    } else {
        Ok(unsafe { OwnedHandle::from_raw_handle(raw.cast()) })
    }
}
fn raw(handle: &OwnedHandle) -> HANDLE {
    handle.as_raw_handle().cast()
}

struct Console(HPCON);
impl Drop for Console {
    fn drop(&mut self) {
        unsafe { ClosePseudoConsole(self.0) }
    }
}

struct Attributes {
    data: Vec<usize>,
}
impl Attributes {
    fn new(attribute: usize, value: *const c_void, size: usize) -> io::Result<Self> {
        let mut bytes = 0;
        unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut bytes) };
        if bytes == 0 {
            return Err(last());
        }
        let mut data = vec![0usize; bytes.div_ceil(std::mem::size_of::<usize>())];
        let ptr = data.as_mut_ptr().cast();
        check(unsafe { InitializeProcThreadAttributeList(ptr, 1, 0, &mut bytes) })?;
        let attributes = Self { data };
        check(unsafe {
            UpdateProcThreadAttribute(
                attributes.ptr(),
                0,
                attribute,
                value,
                size,
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        })?;
        Ok(attributes)
    }
    fn ptr(&self) -> *mut c_void {
        self.data.as_ptr().cast_mut().cast()
    }
}
impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.ptr()) }
    }
}

fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let mut reader = std::ptr::null_mut();
    let mut writer = std::ptr::null_mut();
    check(unsafe {
        CreatePipe(
            &mut reader,
            &mut writer,
            std::ptr::null::<SECURITY_ATTRIBUTES>(),
            0,
        )
    })?;
    Ok((handle(reader)?, handle(writer)?))
}

fn terminal_input(bytes: &[u8]) -> Vec<u8> {
    bytes
        .iter()
        .map(|byte| if *byte == b'\n' { b'\r' } else { *byte })
        .collect()
}

use crate::windows_cmd::{command_line, cwd};

pub struct Terminal {
    pub shell_name: &'static str,
    scope: crate::terminal::InputScope,
    output: Receiver<io::Result<Vec<u8>>>,
    console: Option<Console>,
    eof: bool,
    tail: Vec<u8>,
    job: OwnedHandle,
    process: OwnedHandle,
    pid: u32,
    input: SyncSender<Vec<u8>>,
    input_error: Receiver<io::Error>,
    stopped: bool,
    supervised: bool,
}

impl Terminal {
    pub(crate) fn private_service(
        root: &Path,
        cols: u16,
        rows: u16,
        script: &str,
        bindings: &[(String, crate::vault::Secret)],
    ) -> io::Result<Self> {
        if script.trim().is_empty() || script.chars().any(char::is_control) {
            return Err(io::Error::other("Invalid protected service command"));
        }
        crate::policy::check(root, crate::policy::Action::Secret)?;
        let env = crate::windows_cmd::PrivateEnvironment::build(
            bindings
                .iter()
                .map(|(name, secret)| (name.as_str(), secret.bytes())),
        )?;
        Self::launch(root, cols, rows, Some(script), Some(env), None, false)
    }
    pub fn open(root: &Path, cols: u16, rows: u16) -> io::Result<Self> {
        Self::launch(root, cols, rows, None, None, None, false)
    }

    pub fn service(root: &Path, cols: u16, rows: u16, command: &str) -> io::Result<Self> {
        if command.trim().is_empty() || command.chars().any(char::is_control) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected one foreground command",
            ));
        }
        Self::launch(root, cols, rows, Some(command), None, None, false)
    }

    /// A short console job may exit before ConPTY paints its last frame.
    /// The non-interactive supervisor needs the actual stdout and stderr bytes.
    pub fn supervised(root: &Path, command: &str) -> io::Result<Self> {
        if command.trim().is_empty() || command.chars().any(char::is_control) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected one foreground command",
            ));
        }
        Self::launch(root, 96, 12, Some(command), None, None, true)
    }
    pub(crate) fn remote(
        root: &Path,
        cols: u16,
        rows: u16,
        review: &crate::ssh::Review,
    ) -> io::Result<Self> {
        crate::ssh::check(root)?;
        Self::launch(root, cols, rows, None, None, Some(review), false)
    }
    fn launch(
        root: &Path,
        cols: u16,
        rows: u16,
        script: Option<&str>,
        env: Option<crate::windows_cmd::PrivateEnvironment>,
        remote: Option<&crate::ssh::Review>,
        supervised: bool,
    ) -> io::Result<Self> {
        let scope = crate::terminal::InputScope::new(root, remote.is_some())?;
        if cols == 0 || rows == 0 || cols > i16::MAX as u16 || rows > i16::MAX as u16 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid terminal size",
            ));
        }
        let root = root.canonicalize()?;
        if !root.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "workspace must be a directory",
            ));
        }
        let system = std::env::var_os("SystemRoot").ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "Windows SystemRoot unavailable")
        })?;
        let shell_name = if remote.is_none() && script.is_none() {
            crate::layout::Program::Shell.load(&root)?
        } else {
            "cmd"
        };
        let executable = if let Some(ssh) = remote {
            ssh.executable().to_owned()
        } else if shell_name == "PowerShell" {
            Path::new(&system)
                .join("System32/WindowsPowerShell/v1.0/powershell.exe")
                .canonicalize()?
        } else {
            Path::new(&system).join("System32/cmd.exe").canonicalize()?
        };
        if !executable.is_file() || executable.starts_with(&root) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "system command processor unavailable",
            ));
        }

        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        let mut inherited = [std::ptr::null_mut(); 2];
        let mut child_output = None;
        let mut console_ends = None;
        let null_device: OwnedHandle;
        let pipes;
        let attributes;
        if env.is_some() || supervised {
            // Protected services inherit only NUL. Supervisor jobs also inherit one output pipe.
            null_device = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(r"\\.\NUL")?
                .into();
            let nul = raw(&null_device);
            check(unsafe { SetHandleInformation(nul, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) })?;
            inherited[0] = nul;
            let output = if supervised && env.is_none() {
                let (reader, writer) = pipe()?;
                let out = raw(&writer);
                check(unsafe {
                    SetHandleInformation(out, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT)
                })?;
                inherited[1] = out;
                child_output = Some(writer);
                pipes = Some((None, None, reader));
                out
            } else {
                pipes = None;
                nul
            };
            let count = if child_output.is_some() { 2 } else { 1 };
            attributes = Attributes::new(
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                inherited.as_ptr().cast(),
                std::mem::size_of_val(&inherited[..count]),
            )?;
            startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            startup.StartupInfo.hStdInput = nul;
            startup.StartupInfo.hStdOutput = output;
            startup.StartupInfo.hStdError = output;
        } else {
            // Explicit null handles let ConPTY supply stdio even when the parent redirects it.
            startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            let (console_input, app_input) = pipe()?;
            let (app_output, console_output) = pipe()?;
            for endpoint in [&console_input, &app_input, &app_output, &console_output] {
                check(unsafe { SetHandleInformation(raw(endpoint), HANDLE_FLAG_INHERIT, 0) })?;
            }

            let mut pseudo = 0;
            let size = COORD {
                X: cols as i16,
                Y: rows as i16,
            };
            let hr = unsafe {
                CreatePseudoConsole(
                    size,
                    raw(&console_input),
                    raw(&console_output),
                    0,
                    &mut pseudo,
                )
            };
            if hr < 0 {
                return Err(io::Error::from_raw_os_error(hr));
            }
            let console = Console(pseudo);
            // Retain the console endpoints through CreateProcessW.
            console_ends = Some((console_input, console_output));
            attributes = Attributes::new(
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                console.0 as *const c_void,
                std::mem::size_of::<HPCON>(),
            )?;
            pipes = Some((Some(console), Some(app_input), app_output));
        }
        startup.lpAttributeList = attributes.ptr();

        let job = handle(unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) })?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        check(unsafe {
            SetInformationJobObject(
                raw(&job),
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        })?;

        let program = wide(executable.as_os_str());
        let raw_line = if shell_name == "PowerShell" {
            "powershell.exe -NoLogo -NoProfile -NoExit".to_string()
        } else {
            remote.map_or_else(|| command_line(script), crate::ssh::Review::windows_line)
        };
        let mut line = wide(OsStr::new(&raw_line));
        let plain = cwd(root
            .to_str()
            .ok_or_else(|| io::Error::other("Invalid Windows directory"))?)?;
        let cwd = wide(OsStr::new(plain));
        let inherit_handles = env.is_some() || supervised;
        let env = if remote.is_some() {
            Some(crate::windows_cmd::PrivateEnvironment::ssh()?)
        } else {
            env
        };
        let mut info = PROCESS_INFORMATION::default();
        check(unsafe {
            CreateProcessW(
                program.as_ptr(),
                line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                i32::from(inherit_handles),
                // ConPTY provides its own console. CREATE_NO_WINDOW would unset its console handle.
                (if inherit_handles { CREATE_NO_WINDOW } else { 0 })
                    | CREATE_SUSPENDED
                    | EXTENDED_STARTUPINFO_PRESENT
                    | if env.is_some() {
                        CREATE_UNICODE_ENVIRONMENT
                    } else {
                        0
                    },
                env.as_ref()
                    .map_or(std::ptr::null(), |e| e.units().as_ptr().cast()),
                cwd.as_ptr(),
                (&startup as *const STARTUPINFOEXW).cast(),
                &mut info,
            )
        })?;
        drop(console_ends);
        drop(child_output);
        drop(env);
        let process = handle(info.hProcess)?;
        let thread = handle(info.hThread)?;
        if unsafe { AssignProcessToJobObject(raw(&job), raw(&process)) } == 0 {
            let error = last();
            unsafe { windows_sys::Win32::System::Threading::TerminateProcess(raw(&process), 1) };
            return Err(error);
        }
        if unsafe { ResumeThread(raw(&thread)) } == u32::MAX {
            unsafe { TerminateJobObject(raw(&job), 1) };
            return Err(last());
        }
        drop(thread);

        let Some((console, app_input, app_output)) = pipes else {
            return Ok(Self {
                output: mpsc::channel().1,
                console: None,
                eof: true,
                tail: Vec::new(),
                job,
                process,
                pid: info.dwProcessId,
                shell_name,
                scope,
                input: mpsc::sync_channel(0).0,
                input_error: mpsc::channel().1,
                stopped: false,
                supervised,
            });
        };
        const QUEUE: usize = 32;
        let (sender, incoming) = mpsc::sync_channel::<Vec<u8>>(QUEUE);
        let (output, receiver) = mpsc::sync_channel(32);
        let (errors, input_error) = mpsc::sync_channel(1);
        let writer_scope = scope.clone();
        std::thread::spawn(move || {
            let Some(app_input) = app_input else { return };
            while let Ok(bytes) = incoming.recv() {
                let mut offset = 0;
                while offset < bytes.len() {
                    if let Err(error) = writer_scope.check_bytes(&bytes) {
                        // Discard waiting input without keeping the output channel open.
                        // If a prefix reached ConPTY the next line could complete it.
                        for _ in incoming.try_iter().take(QUEUE) {}
                        let _ = errors.try_send(error);
                        if offset != 0 {
                            return;
                        }
                        break;
                    }
                    let mut written = 0;
                    let remaining = &bytes[offset..];
                    let ok = unsafe {
                        WriteFile(
                            raw(&app_input),
                            remaining.as_ptr(),
                            remaining.len() as u32,
                            &mut written,
                            std::ptr::null_mut(),
                        )
                    };
                    if ok == 0 || written == 0 {
                        return;
                    }
                    offset += written as usize;
                }
            }
        });
        std::thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            loop {
                let mut count = 0;
                let ok = unsafe {
                    ReadFile(
                        raw(&app_output),
                        buffer.as_mut_ptr(),
                        buffer.len() as u32,
                        &mut count,
                        std::ptr::null_mut(),
                    )
                };
                if ok == 0 || count == 0 {
                    break;
                }
                if output.send(Ok(buffer[..count as usize].to_vec())).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            output: receiver,
            console,
            eof: false,
            tail: Vec::new(),
            job,
            process,
            pid: info.dwProcessId,
            shell_name,
            scope,
            input: sender,
            input_error,
            stopped: false,
            supervised,
        })
    }

    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.scope.check_bytes(bytes)?;
        if bytes.len() > 4096 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "terminal input exceeds 4096 bytes",
            ));
        }
        self.input
            .try_send(terminal_input(bytes))
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => io::ErrorKind::WouldBlock.into(),
                mpsc::TrySendError::Disconnected(_) => io::ErrorKind::BrokenPipe.into(),
            })
    }
    pub fn interrupt(&mut self) -> io::Result<()> {
        self.write(&[3])
    }
    pub fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        if cols == 0 || rows == 0 || cols > i16::MAX as u16 || rows > i16::MAX as u16 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid terminal size",
            ));
        }
        let hr = unsafe {
            ResizePseudoConsole(
                self.console.as_ref().ok_or(io::ErrorKind::BrokenPipe)?.0,
                COORD {
                    X: cols as i16,
                    Y: rows as i16,
                },
            )
        };
        if hr < 0 {
            Err(io::Error::from_raw_os_error(hr))
        } else {
            Ok(())
        }
    }
    pub fn read_available(&mut self) -> io::Result<Vec<u8>> {
        if let Ok(error) = self.input_error.try_recv() {
            return Err(error);
        }
        let mut bytes = std::mem::take(&mut self.tail);
        while bytes.len() < 64 * 1024 {
            match self.output.try_recv() {
                Ok(Ok(chunk)) => bytes.extend(chunk),
                Ok(Err(error)) => return Err(error),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.eof = true;
                    break;
                }
            }
        }
        Ok(bytes)
    }
    pub fn pid(&self) -> u32 {
        self.pid
    }
    fn close_console(&mut self) {
        if let Some(console) = self.console.take() {
            // Close can block until the reader drains the last ConPTY frame.
            std::thread::spawn(move || drop(console));
        }
    }
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        match unsafe { WaitForSingleObject(raw(&self.process), 0) } {
            WAIT_TIMEOUT => Ok(None),
            WAIT_OBJECT_0 => {
                // Descendants may still hold a supervisor pipe after the foreground command exits.
                if self.console.is_none() && !self.eof && !self.stopped && self.supervised {
                    check(unsafe { TerminateJobObject(raw(&self.job), 1) })?;
                    self.stopped = true;
                }
                self.close_console();
                if !self.eof {
                    return Ok(None);
                }

                let mut code = 0;
                check(unsafe { GetExitCodeProcess(raw(&self.process), &mut code) })?;
                Ok(Some(ExitStatus::from_raw(code)))
            }
            _ => Err(last()),
        }
    }
    pub fn stop(&mut self) -> io::Result<()> {
        if !self.stopped {
            check(unsafe { TerminateJobObject(raw(&self.job), 1) })?;
            self.stopped = true;
            self.close_console();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
            while let Ok(chunk) = self
                .output
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            {
                self.tail.extend(chunk?);
                if self.tail.len() > 512 * 1024 || std::time::Instant::now() >= deadline {
                    break;
                }
            }
        }
        Ok(())
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if !self.stopped {
            // Only the explicitly owned job is affected; never wait for IO on UI teardown.
            unsafe {
                TerminateJobObject(raw(&self.job), 1);
            }
        }
        self.close_console();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_mode_has_no_autorun_and_input_is_bounded() {
        assert_eq!(command_line(None), "cmd.exe /D");
        assert_eq!(
            command_line(Some("echo test")),
            r#"cmd.exe /D /Q /S /C "echo test""#
        );
        assert_eq!(wide(OsStr::new("한글")).last(), Some(&0));
        assert_eq!(terminal_input(b"dir\n"), b"dir\r");
    }
}
