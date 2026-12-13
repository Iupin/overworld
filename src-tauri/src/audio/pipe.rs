//! Win32 plumbing for the audio stream: a manual-reset event, and the server end of the
//! named pipe, with overlapped I/O so every wait can be cut short by the stop event.

use crate::error::Result;

/// Advisory size of the pipe's output buffer.
const PIPE_BUFFER_BYTES: u32 = 1 << 20;

use windows::Win32::Foundation::{CloseHandle, HANDLE};

/// A manual-reset Win32 event.
pub(super) struct Event(HANDLE);

// SAFETY: an event handle may be used from any thread.
unsafe impl Send for Event {}
// SAFETY: as above; SetEvent/ResetEvent/waits are thread-safe.
unsafe impl Sync for Event {}

impl Event {
    pub(super) fn new() -> Result<Event> {
        use windows::Win32::System::Threading::CreateEventW;
        // SAFETY: plain creation of an unnamed manual-reset event, initially unset.
        let handle = unsafe { CreateEventW(None, true, false, windows::core::PCWSTR::null()) }
            .map_err(std::io::Error::from)?;
        Ok(Event(handle))
    }

    pub(super) fn set(&self) {
        // SAFETY: valid event handle owned by `self`.
        let _ = unsafe { windows::Win32::System::Threading::SetEvent(self.0) };
    }

    fn reset(&self) {
        // SAFETY: valid event handle owned by `self`.
        let _ = unsafe { windows::Win32::System::Threading::ResetEvent(self.0) };
    }

    /// Waits up to `ms`; returns whether the event is set.
    pub(super) fn wait(&self, ms: u32) -> bool {
        use windows::Win32::Foundation::WAIT_OBJECT_0;
        // SAFETY: valid event handle owned by `self`.
        let woke = unsafe { windows::Win32::System::Threading::WaitForSingleObject(self.0, ms) };
        woke == WAIT_OBJECT_0
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by `self` and closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// The server end of a single-instance, outbound, byte-mode, local-only named pipe that
/// only the current user and SYSTEM may open, used with overlapped I/O so every wait can
/// be cut short by the stop event.
pub(super) struct Pipe {
    handle: HANDLE,
    /// Completion event for the one operation in flight.
    io: Event,
}

// SAFETY: the pipe handle may be used from any thread; only the writer uses it.
unsafe impl Send for Pipe {}
// SAFETY: as above; `Pipe` is only ever used by one thread at a time.
unsafe impl Sync for Pipe {}

impl Pipe {
    pub(super) fn create(name: &str) -> Result<Pipe> {
        use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows::Win32::Storage::FileSystem::{
            FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_OUTBOUND,
        };
        use windows::Win32::System::Pipes::{
            CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
        };

        let io = Event::new()?;
        let security = OwnedSecurityDescriptor::from_sddl(&pipe_sddl(&current_user_sid()?))?;
        let attributes = windows::Win32::Security::SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<windows::Win32::Security::SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: security.0 .0,
            bInheritHandle: false.into(),
        };
        let wide = windows::core::HSTRING::from(name);
        // SAFETY: `wide`, `attributes` and the descriptor it points to outlive the call;
        // one instance, so a second server with the same name fails instead of sharing it.
        let handle = unsafe {
            CreateNamedPipeW(
                &wide,
                PIPE_ACCESS_OUTBOUND | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                PIPE_BUFFER_BYTES,
                0,
                0,
                Some(&attributes),
            )
        };
        if handle.is_invalid() || handle == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(Pipe { handle, io })
    }

    /// Waits for a client. `Ok(false)` when `stop` was set first.
    pub(super) fn connect(&self, stop: &Event) -> std::io::Result<bool> {
        use windows::Win32::Foundation::{ERROR_IO_PENDING, ERROR_PIPE_CONNECTED};
        use windows::Win32::System::Pipes::ConnectNamedPipe;

        let mut overlapped = self.overlapped();
        // SAFETY: `overlapped` lives on this stack frame until `finish` has made sure the
        // operation is complete or cancelled.
        match unsafe { ConnectNamedPipe(self.handle, Some(&mut overlapped)) } {
            Ok(()) => Ok(true),
            Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => Ok(true),
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                Ok(self.finish(&mut overlapped, stop)?.is_some())
            }
            Err(e) => Err(os_error(&e)),
        }
    }

    /// Writes all of `data`. `Ok(false)` when `stop` was set first.
    pub(super) fn write_all(&self, mut data: &[u8], stop: &Event) -> std::io::Result<bool> {
        use windows::Win32::Foundation::ERROR_IO_PENDING;
        use windows::Win32::Storage::FileSystem::WriteFile;

        while !data.is_empty() {
            let mut overlapped = self.overlapped();
            // SAFETY: `data` and `overlapped` outlive the operation: `finish` returns only
            // once it is complete or cancelled.
            let started =
                unsafe { WriteFile(self.handle, Some(data), None, Some(&mut overlapped)) };
            let written = match started {
                // Completed at once: the event is set, so `finish` returns immediately.
                Ok(()) => self.finish(&mut overlapped, stop)?,
                Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                    self.finish(&mut overlapped, stop)?
                }
                Err(e) => return Err(os_error(&e)),
            };
            let Some(written) = written else { return Ok(false) };
            if written == 0 {
                return Err(std::io::ErrorKind::WriteZero.into());
            }
            data = data.get(written as usize..).unwrap_or_default();
        }
        Ok(true)
    }

    fn overlapped(&self) -> windows::Win32::System::IO::OVERLAPPED {
        self.io.reset();
        windows::Win32::System::IO::OVERLAPPED { hEvent: self.io.0, ..Default::default() }
    }

    /// Waits for the operation on `overlapped` or for `stop`. Returns the bytes
    /// transferred, or `None` after cancelling the operation because `stop` was set.
    /// Never returns while the operation can still touch `overlapped` or its buffer.
    fn finish(
        &self,
        overlapped: &mut windows::Win32::System::IO::OVERLAPPED,
        stop: &Event,
    ) -> std::io::Result<Option<u32>> {
        use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
        use windows::Win32::System::Threading::{WaitForMultipleObjects, INFINITE};
        use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult};

        // SAFETY: both handles are valid events owned by `self` and the caller.
        let woke = unsafe { WaitForMultipleObjects(&[self.io.0, stop.0], false, INFINITE) };
        let mut transferred = 0u32;
        if woke == WAIT_OBJECT_0 {
            // SAFETY: the operation has completed; `overlapped` is the one it used.
            unsafe { GetOverlappedResult(self.handle, overlapped, &mut transferred, false) }
                .map_err(|e| os_error(&e))?;
            return Ok(Some(transferred));
        }
        let wait_error = std::io::Error::last_os_error();
        // SAFETY: cancels only this operation, then waits until the system no longer uses
        // `overlapped` (the cancelled or completed result is ignored).
        unsafe {
            let _ = CancelIoEx(self.handle, Some(overlapped));
            let _ = GetOverlappedResult(self.handle, overlapped, &mut transferred, true);
        }
        let stopped = woke.0 == WAIT_OBJECT_0.0 + 1;
        if stopped || woke == WAIT_TIMEOUT {
            Ok(None)
        } else {
            Err(wait_error)
        }
    }
}

/// The Win32 error inside an HRESULT as a plain OS error (so it reads e.g. "The pipe is
/// being closed. (os error 232)"); other HRESULTs are kept as they are.
fn os_error(err: &windows::core::Error) -> std::io::Error {
    const FACILITY_WIN32: i32 = 7;
    let code = err.code().0;
    if (code >> 16) & 0x1fff == FACILITY_WIN32 {
        std::io::Error::from_raw_os_error(code & 0xffff)
    } else {
        std::io::Error::other(err.clone())
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        use windows::Win32::System::Pipes::DisconnectNamedPipe;
        // SAFETY: no operation is in flight (every one is finished before its function
        // returns); the handle is owned by `self` and closed once.
        unsafe {
            let _ = DisconnectNamedPipe(self.handle);
            let _ = CloseHandle(self.handle);
        }
    }
}

/// A security descriptor allocated by `ConvertStringSecurityDescriptorToSecurityDescriptorW`,
/// freed with `LocalFree`.
struct OwnedSecurityDescriptor(windows::Win32::Security::PSECURITY_DESCRIPTOR);

impl OwnedSecurityDescriptor {
    fn from_sddl(sddl: &str) -> std::io::Result<OwnedSecurityDescriptor> {
        use windows::Win32::Security::Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
        };
        let mut descriptor = windows::Win32::Security::PSECURITY_DESCRIPTOR::default();
        let wide = windows::core::HSTRING::from(sddl);
        // SAFETY: `wide` outlives the call; the descriptor is owned by the result.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &wide,
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
        }
        .map_err(|e| os_error(&e))?;
        Ok(OwnedSecurityDescriptor(descriptor))
    }
}

impl Drop for OwnedSecurityDescriptor {
    fn drop(&mut self) {
        use windows::Win32::Foundation::{LocalFree, HLOCAL};
        // SAFETY: allocated by the conversion above and freed once.
        unsafe { LocalFree(Some(HLOCAL(self.0 .0))) };
    }
}

/// SDDL of the pipe's security descriptor: a protected DACL (nothing inherited) giving
/// full access to SYSTEM and `user_sid` only. The stream carries the microphone, so no
/// other account, not even administrators or Everyone-read as in the default DACL, may
/// open it.
fn pipe_sddl(user_sid: &str) -> String {
    format!("D:P(A;;GA;;;SY)(A;;GA;;;{user_sid})")
}

/// The SID of the user this process runs as, e.g. `"S-1-5-21-...-1001"`.
fn current_user_sid() -> std::io::Result<String> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    // SAFETY: the token handle is closed before returning; `buffer` is u64-aligned and
    // large enough as reported by the first call; the SID string is freed with LocalFree.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).map_err(|e| os_error(&e))?;
        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        let mut buffer = vec![0u64; (needed as usize).div_ceil(8).max(1)];
        let queried = GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            u32::try_from(buffer.len() * 8).unwrap_or(u32::MAX),
            &mut needed,
        );
        let _ = CloseHandle(token);
        queried.map_err(|e| os_error(&e))?;
        let user = &*(buffer.as_ptr().cast::<TOKEN_USER>());
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut text).map_err(|e| os_error(&e))?;
        let sid = text.to_string();
        LocalFree(Some(HLOCAL(text.0.cast())));
        sid.map_err(std::io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pipe's DACL as SDDL, read back from the kernel object.
    fn dacl_sddl(pipe: &Pipe) -> String {
        use windows::core::PWSTR;
        use windows::Win32::Foundation::{LocalFree, HLOCAL};
        use windows::Win32::Security::Authorization::{
            ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo, SE_KERNEL_OBJECT,
        };
        use windows::Win32::Security::{DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};

        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let mut text = PWSTR::null();
        unsafe {
            let status = GetSecurityInfo(
                pipe.handle,
                SE_KERNEL_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                None,
                None,
                Some(&mut descriptor),
            );
            assert!(status.is_ok(), "GetSecurityInfo: {status:?}");
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                1,
                DACL_SECURITY_INFORMATION,
                &mut text,
                None,
            )
            .unwrap();
            let sddl = text.to_string().unwrap();
            LocalFree(Some(HLOCAL(text.0.cast())));
            LocalFree(Some(HLOCAL(descriptor.0)));
            sddl
        }
    }

    #[test]
    fn pipe_grants_access_only_to_the_current_user_and_system() {
        let name = format!(r"\\.\pipe\overworld-audio-dacl-test-{}", std::process::id());
        let pipe = Pipe::create(&name).unwrap();
        let sddl = dacl_sddl(&pipe);
        let user = current_user_sid().unwrap();
        assert!(sddl.starts_with("D:P"), "DACL must not inherit: {sddl}");
        assert_eq!(sddl.matches("(A;").count(), 2, "exactly two allow entries: {sddl}");
        assert!(sddl.contains(";;;SY)"), "SYSTEM missing: {sddl}");
        assert!(sddl.contains(&format!(";;;{user})")), "current user missing: {sddl}");
        assert!(!sddl.contains(";;;WD)") && !sddl.contains(";;;AN)"), "{sddl}");
    }

    #[test]
    #[ignore = "measures this machine's 10 ms wait granularity; run with --ignored --nocapture"]
    fn print_writer_wake_jitter() {
        let event = Event::new().unwrap();
        let mut intervals: Vec<f64> = Vec::new();
        let mut last = std::time::Instant::now();
        for _ in 0..500 {
            event.wait(10);
            let now = std::time::Instant::now();
            intervals.push((now - last).as_secs_f64() * 1000.0);
            last = now;
        }
        intervals.sort_by(f64::total_cmp);
        let mean = intervals.iter().sum::<f64>() / intervals.len() as f64;
        let pct = |p: f64| intervals[((intervals.len() - 1) as f64 * p) as usize];
        println!(
            "10 ms wait: mean {mean:.2} ms, p50 {:.2}, p99 {:.2}, max {:.2}",
            pct(0.5),
            pct(0.99),
            pct(1.0)
        );
    }

    #[test]
    fn pipe_sddl_is_protected_and_names_system_and_the_user() {
        assert_eq!(
            pipe_sddl("S-1-5-21-1-2-3-1001"),
            "D:P(A;;GA;;;SY)(A;;GA;;;S-1-5-21-1-2-3-1001)"
        );
    }
}
