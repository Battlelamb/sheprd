//! Minimal Win32 ConPTY FFI wrapper implementing [`PtyHost`] on Windows.
//!
//! All `unsafe` Win32 calls (`CreatePipe`, `CreatePseudoConsole`,
//! `ResizePseudoConsole`, `ClosePseudoConsole`, `CreateProcessW`,
//! `InitializeProcThreadAttributeList`, `UpdateProcThreadAttribute`,
//! `WaitForSingleObject`, `GetExitCodeProcess`, `TerminateProcess`,
//! `OpenProcess`) are isolated in this module behind RAII handle wrappers.

#![allow(unsafe_code)]

use std::{
    ffi::{OsStr, c_void},
    fs::File,
    io::{self, Read, Write},
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
    ptr::{null, null_mut},
    sync::Mutex,
};

use sheprd_daemon::holder_protocol::Process;
use windows_sys::Win32::{
    Foundation::{ERROR_ACCESS_DENIED, HANDLE, INVALID_HANDLE_VALUE, STILL_ACTIVE, WAIT_OBJECT_0},
    System::{
        Console::{COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole},
        Pipes::CreatePipe,
        Threading::{
            CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
            EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, InitializeProcThreadAttributeList,
            LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcess, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
            PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
            QueryFullProcessImageNameW, STARTUPINFOEXW, TerminateProcess,
            UpdateProcThreadAttribute, WaitForSingleObject,
        },
    },
};

use super::{
    WindowsSignalAction, build_windows_env_block, classify_signal, conpty_coord,
    is_windows_pipe_eof, normalize_windows_cwd, program_display_name, quote_windows_cmdline,
    resolve_windows_shell,
};
use crate::pty::{
    Error, Result,
    host::{PtyExitStatus, PtyHost, PtySpawnConfig, resolve_osc7577_token},
};

/// RAII wrapper around a Windows `HPCON` pseudo-console handle.
struct PseudoConsole(HPCON);

// SAFETY: `HPCON` is an opaque kernel/conhost handle synchronized by `Mutex`
// on resize and close.
unsafe impl Send for PseudoConsole {}

impl Drop for PseudoConsole {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a live `HPCON` returned by `CreatePseudoConsole`
        // and is closed exactly once here.
        unsafe {
            ClosePseudoConsole(self.0);
        }
    }
}

/// RAII wrapper around a heap-allocated `PROC_THREAD_ATTRIBUTE_LIST`.
struct ProcThreadAttrList {
    // `usize` elements guarantee pointer alignment for the opaque Win32 list.
    storage: Vec<usize>,
}

impl ProcThreadAttrList {
    fn new_with_pseudoconsole(hpc: HPCON) -> io::Result<Self> {
        let mut byte_len: usize = 0;
        // SAFETY: Querying the required buffer size with a null pointer is the
        // documented two-step `InitializeProcThreadAttributeList` protocol.
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut byte_len);
        }
        if byte_len == 0 {
            return Err(io::Error::last_os_error());
        }
        let words = byte_len.div_ceil(size_of::<usize>());
        let mut storage = vec![0usize; words];
        // SAFETY: `storage` is aligned to `usize` and has at least `byte_len` bytes.
        let ok = unsafe {
            InitializeProcThreadAttributeList(storage.as_mut_ptr().cast(), 1, 0, &mut byte_len)
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut list = Self { storage };
        // SAFETY: `list.as_mut_ptr()` was initialized above for 1 attribute.
        // Per Win32 docs for `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE`, `lpValue`
        // is the `HPCON` handle value itself (not a pointer to it).
        let updated = unsafe {
            UpdateProcThreadAttribute(
                list.as_mut_ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                hpc as *const c_void,
                size_of::<HPCON>(),
                null_mut(),
                null(),
            )
        };
        if updated == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(list)
    }

    fn as_mut_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.storage.as_mut_ptr().cast()
    }
}

impl Drop for ProcThreadAttrList {
    fn drop(&mut self) {
        // SAFETY: `self.storage` holds an initialized attribute list that has
        // not yet been deleted.
        unsafe {
            DeleteProcThreadAttributeList(self.as_mut_ptr());
        }
    }
}

/// Blocking reader over the ConPTY output pipe that maps `ERROR_BROKEN_PIPE` /
/// `ERROR_NO_DATA` to clean EOF (`Ok(0)`).
struct WindowsPtyReader(File);

impl Read for WindowsPtyReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.0.read(buf) {
                Ok(n) => return Ok(n),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if is_windows_pipe_eof(&error) => return Ok(0),
                Err(error) => return Err(error),
            }
        }
    }
}

/// Windows ConPTY [`PtyHost`] owning the pseudo-console, anonymous I/O pipes,
/// and direct child process handle.
///
/// Field declaration order is significant for drop safety: `output_read` and
/// `input_write` drop BEFORE `pseudo_console` so `ClosePseudoConsole` never
/// blocks waiting on an unread local pipe buffer, followed by `process`.
pub(crate) struct WindowsPtyHost {
    output_read: File,
    input_write: File,
    pseudo_console: Mutex<Option<PseudoConsole>>,
    process: OwnedHandle,
    pid: u32,
    exit_status: Option<PtyExitStatus>,
    initial_cwd: PathBuf,
    argv: Vec<String>,
    program_name: String,
    osc7577_token: String,
}

impl WindowsPtyHost {
    /// Creates a Windows ConPTY pseudo-console, spawns the configured shell or
    /// command inside it with `OSC7577_TOKEN` injected, and returns the live
    /// [`WindowsPtyHost`].
    pub(crate) fn spawn(config: PtySpawnConfig) -> Result<Self> {
        let (coord_x, coord_y) = conpty_coord(config.cols, config.rows);
        let argv = resolve_windows_shell(&config.argv);
        let program = argv
            .first()
            .cloned()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| Error::Spawn {
                program: String::new(),
                source: io::Error::new(io::ErrorKind::InvalidInput, "empty PTY command"),
            })?;
        let program_name = program_display_name(&program);

        let (pty_in_read, pty_in_write) = create_anonymous_pipe()?;
        let (pty_out_read, pty_out_write) = create_anonymous_pipe()?;

        let mut raw_hpc: HPCON = 0;
        let size = COORD {
            X: coord_x,
            Y: coord_y,
        };
        // SAFETY: `pty_in_read` and `pty_out_write` are valid pipe handles and
        // `raw_hpc` receives the created pseudo-console handle on success.
        let hr = unsafe {
            CreatePseudoConsole(
                size,
                pty_in_read.as_raw_handle(),
                pty_out_write.as_raw_handle(),
                0,
                &mut raw_hpc,
            )
        };
        if hr < 0 {
            return Err(Error::Io(io::Error::from_raw_os_error(hr)));
        }
        let pseudo_console = PseudoConsole(raw_hpc);

        // `CreatePseudoConsole` duplicated the child ends of the pipes; drop
        // our local copies immediately so `pty_out_read` observes EOF as soon
        // as ConPTY tears down.
        drop(pty_in_read);
        drop(pty_out_write);

        let mut attr_list = ProcThreadAttrList::new_with_pseudoconsole(pseudo_console.0)?;

        let token = resolve_osc7577_token(config.osc7577_token);
        let inherited: Vec<_> = std::env::vars_os().collect();
        let env_block = build_windows_env_block(&inherited, &config.env, &token);

        let cwd = normalize_windows_cwd(&config.cwd);
        let cwd_wide = encode_wide_null(cwd.as_os_str());
        let mut cmdline_wide = encode_wide_null(OsStr::new(&quote_windows_cmdline(&argv)));

        // SAFETY: `STARTUPINFOEXW` and `PROCESS_INFORMATION` are plain C structs
        // where all-zero initialization is valid.
        let mut startup_info: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        startup_info.StartupInfo.cb =
            u32::try_from(size_of::<STARTUPINFOEXW>()).unwrap_or(u32::MAX);
        startup_info.lpAttributeList = attr_list.as_mut_ptr();

        // SAFETY: Zero-initialized `PROCESS_INFORMATION` output buffer.
        let mut proc_info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };

        // SAFETY: All pointers (`cmdline_wide`, `env_block`, `cwd_wide`,
        // `startup_info`, `proc_info`) are valid and NUL-terminated for the
        // duration of `CreateProcessW`. `cmdline_wide` is mutable as required.
        let created = unsafe {
            CreateProcessW(
                null(),
                cmdline_wide.as_mut_ptr(),
                null(),
                null(),
                0,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                env_block.as_ptr().cast(),
                cwd_wide.as_ptr(),
                &startup_info.StartupInfo,
                &mut proc_info,
            )
        };
        if created == 0 {
            return Err(Error::Spawn {
                program,
                source: io::Error::last_os_error(),
            });
        }

        // SAFETY: `CreateProcessW` succeeded, transferring ownership of both
        // process and primary thread handles to us.
        let process = unsafe { OwnedHandle::from_raw_handle(proc_info.hProcess) };
        let thread = unsafe { OwnedHandle::from_raw_handle(proc_info.hThread) };
        drop(thread);
        drop(attr_list);

        Ok(Self {
            output_read: File::from(pty_out_read),
            input_write: File::from(pty_in_write),
            pseudo_console: Mutex::new(Some(pseudo_console)),
            process,
            pid: proc_info.dwProcessId,
            exit_status: None,
            initial_cwd: cwd,
            argv,
            program_name,
            osc7577_token: token,
        })
    }

    fn terminate_child(&self, exit_code: u32) -> Result<()> {
        // SAFETY: `self.process` is a valid owned process handle.
        let ok = unsafe { TerminateProcess(self.process.as_raw_handle(), exit_code) };
        if ok == 0 {
            let err = io::Error::last_os_error();
            // `TerminateProcess` returns `ERROR_ACCESS_DENIED` if the child
            // already exited before the call raced to it.
            if err.raw_os_error() != Some(ERROR_ACCESS_DENIED as i32) {
                return Err(Error::Io(err));
            }
        }
        Ok(())
    }
}

impl PtyHost for WindowsPtyHost {
    fn try_clone_reader(&self) -> Result<Box<dyn Read + Send>> {
        let dup = self.output_read.try_clone()?;
        Ok(Box::new(WindowsPtyReader(dup)))
    }

    fn try_clone_writer(&self) -> Result<Box<dyn Write + Send>> {
        let dup = self.input_write.try_clone()?;
        Ok(Box::new(dup))
    }

    fn read_output(&mut self, buf: &mut [u8]) -> Result<usize> {
        loop {
            match self.output_read.read(buf) {
                Ok(n) => return Ok(n),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if is_windows_pipe_eof(&error) => return Ok(0),
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn write_input(&mut self, bytes: &[u8]) -> Result<()> {
        self.input_write.write_all(bytes)?;
        Ok(())
    }

    fn resize(&self, cols: u16, rows: u16, _pixel_w: u16, _pixel_h: u16) -> Result<()> {
        let (x, y) = conpty_coord(cols, rows);
        let guard = self
            .pseudo_console
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(pc) = guard.as_ref() else {
            return Ok(());
        };
        let size = COORD { X: x, Y: y };
        // SAFETY: `pc.0` is live while `guard` is held.
        let hr = unsafe { ResizePseudoConsole(pc.0, size) };
        if hr < 0 {
            return Err(Error::Io(io::Error::from_raw_os_error(hr)));
        }
        Ok(())
    }

    fn signal(&self, sig: i32) -> Result<()> {
        match classify_signal(sig)? {
            WindowsSignalAction::CtrlC => {
                // Writing ETX (`0x03`) into ConPTY input lets conhost synthesize
                // `CTRL_C_EVENT` directly inside the pseudoconsole even when
                // `pty-holder` itself is detached from any console.
                (&self.input_write).write_all(&[0x03])?;
                Ok(())
            }
            WindowsSignalAction::CtrlBreak => {
                (&self.input_write).write_all(&[0x1c])?;
                Ok(())
            }
            WindowsSignalAction::Ignore => Ok(()),
            WindowsSignalAction::Terminate(code) => self.terminate_child(code),
        }
    }

    fn kill(&mut self) -> Result<()> {
        let term_res = self.terminate_child(137);
        // Closing ConPTY delivers `CTRL_CLOSE_EVENT` to attached descendants,
        // but `ClosePseudoConsole` waits for the output pipe to drain. Close it
        // off the caller's event-loop thread so a full `EVENT_QUEUE` never
        // deadlocks the reader thread against `ClosePseudoConsole`.
        if let Some(closed) = self
            .pseudo_console
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            close_pseudoconsole_async(closed);
        }
        term_res
    }

    fn foreground_cwd(&self) -> Option<PathBuf> {
        // Live `cwd` updates arrive via OSC 7 from PowerShell / Git Bash; fall
        // back to the initial spawn directory until the first OSC 7 report.
        Some(self.initial_cwd.clone())
    }

    fn foreground_process(&self) -> Option<Process> {
        Some(Process {
            argv: self.argv.clone(),
            name: self.program_name.clone(),
            pid: self.pid,
        })
    }

    fn try_wait_exit(&mut self) -> Result<Option<PtyExitStatus>> {
        if let Some(status) = self.exit_status {
            return Ok(Some(status));
        }
        // SAFETY: `self.process` is a valid owned process handle.
        let wait = unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) };
        if wait != WAIT_OBJECT_0 {
            return Ok(None);
        }
        let mut raw_code: u32 = 0;
        // SAFETY: `self.process` is a valid handle and `raw_code` is writable.
        let ok = unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut raw_code) };
        if ok == 0 {
            return Err(Error::Io(io::Error::last_os_error()));
        }
        if raw_code == STILL_ACTIVE as u32 {
            return Ok(None);
        }
        let status = PtyExitStatus {
            code: Some(raw_code as i32),
            signal: None,
        };
        self.exit_status = Some(status);
        Ok(Some(status))
    }

    fn pid(&self) -> u32 {
        self.pid
    }

    fn osc7577_token(&self) -> &str {
        &self.osc7577_token
    }
}

/// Terminates a Windows process by PID only if its executable image matches
/// `expected_exe`, guarding against OS PID reuse after a worker dies.
pub(crate) fn terminate_pid_matching_exe(pid: u32, expected_exe: &std::path::Path) {
    // SAFETY: `OpenProcess` returns either null or a valid handle that we
    // immediately wrap in `OwnedHandle`.
    let raw = unsafe {
        OpenProcess(
            PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        )
    };
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return;
    }
    // SAFETY: `raw` is a non-null, valid process handle returned by `OpenProcess`.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    let Some(actual_exe) = query_process_image_path(&handle) else {
        return;
    };
    if !super::windows_paths_same_executable(&actual_exe, expected_exe) {
        return;
    }
    // SAFETY: `handle` is owned, opened with `PROCESS_TERMINATE`, and verified
    // to match `expected_exe`.
    unsafe {
        let _ = TerminateProcess(handle.as_raw_handle(), 1);
    }
}

fn query_process_image_path(handle: &OwnedHandle) -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    let mut buf = vec![0u16; 4096];
    let mut len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
    // SAFETY: `handle` is valid with `PROCESS_QUERY_LIMITED_INFORMATION` and
    // `buf` has capacity `len` UTF-16 units.
    let ok = unsafe {
        QueryFullProcessImageNameW(handle.as_raw_handle(), 0, buf.as_mut_ptr(), &mut len)
    };
    if ok == 0 || len == 0 {
        return None;
    }
    let slice = buf.get(..len as usize)?;
    Some(PathBuf::from(OsString::from_wide(slice)))
}

fn close_pseudoconsole_async(pc: PseudoConsole) {
    if std::thread::Builder::new()
        .name("conpty-close".to_owned())
        .spawn(move || drop(pc))
        .is_err()
    {
        // Thread creation failed; best-effort inline teardown.
    }
}

fn create_anonymous_pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let mut read_raw: HANDLE = INVALID_HANDLE_VALUE;
    let mut write_raw: HANDLE = INVALID_HANDLE_VALUE;
    // SAFETY: `CreatePipe` with null `SECURITY_ATTRIBUTES` creates two
    // non-inheritable anonymous pipe handles and writes them to `read_raw` and
    // `write_raw`.
    let ok = unsafe { CreatePipe(&mut read_raw, &mut write_raw, null(), 0) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `CreatePipe` succeeded, transferring ownership of both handles.
    let read = unsafe { OwnedHandle::from_raw_handle(read_raw) };
    let write = unsafe { OwnedHandle::from_raw_handle(write_raw) };
    Ok((read, write))
}

fn encode_wide_null(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}
