use std::io::{self, Read, Write};
use std::path::Path;

pub struct Launched {
    pub stdin: Box<dyn Write + Send>,
    pub stdout: Box<dyn Read + Send>,
    pub handle: Handle,
}

#[cfg(not(windows))]
pub use unix::{Handle, launch};
#[cfg(windows)]
pub use win::{Handle, launch};

#[cfg(not(windows))]
mod unix {
    use std::process::{Child, Command, Stdio};

    use super::*;

    pub struct Handle(Child);

    impl Handle {
        pub fn kill(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    pub fn launch(path: &Path) -> io::Result<Launched> {
        let mut child = Command::new(path)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
        let stdout = child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
        Ok(Launched {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            handle: Handle(child),
        })
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::OsStr;
    use std::fs::File;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{FromRawHandle, RawHandle};
    use std::ptr::{null, null_mut};
    use std::sync::OnceLock;

    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GENERIC_READ, GENERIC_WRITE, HANDLE,
        HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, LocalFree, SetHandleInformation,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSidToSidW, EXPLICIT_ACCESS_W, GRANT_ACCESS, GetNamedSecurityInfoW,
        NO_MULTIPLE_TRUSTEE, SE_FILE_OBJECT, SetEntriesInAclW, SetNamedSecurityInfoW,
        TRUSTEE_IS_SID, TRUSTEE_IS_WELL_KNOWN_GROUP, TRUSTEE_W,
    };
    use windows_sys::Win32::Security::Isolation::{
        CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
    };
    use windows_sys::Win32::Security::{
        ACL, DACL_SECURITY_INFORMATION, FreeSid, NO_INHERITANCE, PSECURITY_DESCRIPTOR, PSID,
        SECURITY_ATTRIBUTES, SECURITY_CAPABILITIES,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
        JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
    };
    use windows_sys::Win32::System::Pipes::CreatePipe;
    use windows_sys::Win32::System::Threading::{
        CREATE_NO_WINDOW, CREATE_SUSPENDED, CreateProcessW, DeleteProcThreadAttributeList,
        EXTENDED_STARTUPINFO_PRESENT, INFINITE, InitializeProcThreadAttributeList,
        LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
        PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, PROCESS_INFORMATION, ResumeThread,
        STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute,
        WaitForSingleObject,
    };

    use super::*;

    const CONTAINER: &str = "com.thelemail.desktop.preview";
    const ALL_APP_PACKAGES: &str = "S-1-15-2-1";
    const MEMORY_LIMIT: usize = 1536 * 1024 * 1024;
    const HRESULT_ALREADY_EXISTS: i32 = (0x8007_0000u32 | ERROR_ALREADY_EXISTS) as i32;

    fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
        s.as_ref().encode_wide().chain(Some(0)).collect()
    }

    fn last() -> io::Error {
        io::Error::last_os_error()
    }

    struct Owned(HANDLE);

    unsafe impl Send for Owned {}

    impl Owned {
        fn take(mut self) -> HANDLE {
            std::mem::replace(&mut self.0, null_mut())
        }
    }

    impl Drop for Owned {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    pub struct Handle {
        job: Owned,
        process: Owned,
    }

    impl Handle {
        pub fn kill(&mut self) {
            unsafe {
                TerminateJobObject(self.job.0, 1);
                TerminateProcess(self.process.0, 1);
                WaitForSingleObject(self.process.0, INFINITE);
            }
        }
    }

    fn container_sid() -> io::Result<PSID> {
        let name = wide(CONTAINER);
        let mut sid: PSID = null_mut();
        let hr = unsafe {
            CreateAppContainerProfile(
                name.as_ptr(),
                name.as_ptr(),
                name.as_ptr(),
                null(),
                0,
                &mut sid,
            )
        };
        if hr == 0 {
            return Ok(sid);
        }
        if hr != HRESULT_ALREADY_EXISTS {
            return Err(io::Error::from_raw_os_error(hr));
        }
        let hr = unsafe { DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid) };
        if hr == 0 {
            Ok(sid)
        } else {
            Err(io::Error::from_raw_os_error(hr))
        }
    }

    fn ocr_library(name: &str) -> bool {
        let name = name.to_ascii_lowercase();
        name.ends_with(".dll")
            && (name == "thelemail_ocr.dll"
                || name.starts_with("tesseract")
                || name.starts_with("leptonica"))
    }

    fn grant_all(path: &Path) -> bool {
        if grant_packages(path).is_err() {
            return false;
        }
        let Some(dir) = path.parent() else {
            return true;
        };
        let Ok(entries) = std::fs::read_dir(dir) else {
            return true;
        };
        for entry in entries.flatten() {
            if entry.file_name().to_str().is_some_and(ocr_library) {
                let _ = grant_packages(&entry.path());
            }
        }
        true
    }

    fn grant_packages(path: &Path) -> io::Result<()> {
        let path = wide(path);
        let sid_text = wide(ALL_APP_PACKAGES);
        unsafe {
            let mut sid: PSID = null_mut();
            if ConvertStringSidToSidW(sid_text.as_ptr(), &mut sid) == 0 {
                return Err(last());
            }
            let mut dacl: *mut ACL = null_mut();
            let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
            let rc = GetNamedSecurityInfoW(
                path.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &mut dacl,
                null_mut(),
                &mut descriptor,
            );
            if rc != ERROR_SUCCESS {
                LocalFree(sid);
                return Err(io::Error::from_raw_os_error(rc as i32));
            }
            let access = EXPLICIT_ACCESS_W {
                grfAccessPermissions: FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
                grfAccessMode: GRANT_ACCESS,
                grfInheritance: NO_INHERITANCE,
                Trustee: TRUSTEE_W {
                    pMultipleTrustee: null_mut(),
                    MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                    TrusteeForm: TRUSTEE_IS_SID,
                    TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
                    ptstrName: sid.cast(),
                },
            };
            let mut updated: *mut ACL = null_mut();
            let rc = SetEntriesInAclW(1, &access, dacl, &mut updated);
            let result = if rc == ERROR_SUCCESS {
                let rc = SetNamedSecurityInfoW(
                    path.as_ptr(),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    null_mut(),
                    null_mut(),
                    updated,
                    null(),
                );
                LocalFree(updated.cast());
                if rc == ERROR_SUCCESS {
                    Ok(())
                } else {
                    Err(io::Error::from_raw_os_error(rc as i32))
                }
            } else {
                Err(io::Error::from_raw_os_error(rc as i32))
            };
            LocalFree(descriptor);
            LocalFree(sid);
            result
        }
    }

    fn pipe() -> io::Result<(Owned, Owned)> {
        let attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: null_mut(),
            bInheritHandle: 1,
        };
        let (mut read, mut write) = (null_mut(), null_mut());
        if unsafe { CreatePipe(&mut read, &mut write, &attrs, 0) } == 0 {
            return Err(last());
        }
        Ok((Owned(read), Owned(write)))
    }

    fn not_inherited(handle: &Owned) -> io::Result<()> {
        if unsafe { SetHandleInformation(handle.0, HANDLE_FLAG_INHERIT, 0) } == 0 {
            return Err(last());
        }
        Ok(())
    }

    fn null_device() -> io::Result<Owned> {
        let attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: null_mut(),
            bInheritHandle: 1,
        };
        let name = wide("NUL");
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                &attrs,
                OPEN_EXISTING,
                0,
                null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(last());
        }
        Ok(Owned(handle))
    }

    fn job() -> io::Result<Owned> {
        let job = unsafe { CreateJobObjectW(null(), null()) };
        if job.is_null() {
            return Err(last());
        }
        let job = Owned(job);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY
            | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        limits.ProcessMemoryLimit = MEMORY_LIMIT;
        let ok = unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            return Err(last());
        }
        Ok(job)
    }

    struct Attributes(Vec<u8>);

    impl Attributes {
        fn new(count: u32) -> io::Result<Self> {
            let mut size = 0usize;
            unsafe { InitializeProcThreadAttributeList(null_mut(), count, 0, &mut size) };
            let mut buf = vec![0u8; size];
            if unsafe {
                InitializeProcThreadAttributeList(buf.as_mut_ptr().cast(), count, 0, &mut size)
            } == 0
            {
                return Err(last());
            }
            Ok(Self(buf))
        }

        fn list(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
            self.0.as_mut_ptr().cast()
        }

        fn set<T>(&mut self, attribute: usize, value: *const T, size: usize) -> io::Result<()> {
            let ok = unsafe {
                UpdateProcThreadAttribute(
                    self.list(),
                    0,
                    attribute,
                    value.cast(),
                    size,
                    null_mut(),
                    null(),
                )
            };
            if ok == 0 { Err(last()) } else { Ok(()) }
        }
    }

    impl Drop for Attributes {
        fn drop(&mut self) {
            unsafe { DeleteProcThreadAttributeList(self.list()) };
        }
    }

    static GRANTED: OnceLock<bool> = OnceLock::new();

    pub fn launch(path: &Path) -> io::Result<Launched> {
        if !*GRANTED.get_or_init(|| grant_all(path)) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let sid = container_sid()?;
        let result = spawn_in(path, sid);
        unsafe { FreeSid(sid) };
        result
    }

    fn spawn_in(path: &Path, sid: PSID) -> io::Result<Launched> {
        let (child_in, parent_in) = pipe()?;
        let (parent_out, child_out) = pipe()?;
        not_inherited(&parent_in)?;
        not_inherited(&parent_out)?;
        let sink = null_device()?;
        let job = job()?;

        let capabilities = SECURITY_CAPABILITIES {
            AppContainerSid: sid,
            Capabilities: null_mut(),
            CapabilityCount: 0,
            Reserved: 0,
        };
        let inherited = [child_in.0, child_out.0, sink.0];
        let mut attributes = Attributes::new(2)?;
        attributes.set(
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
            &capabilities,
            size_of::<SECURITY_CAPABILITIES>(),
        )?;
        attributes.set(
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            inherited.as_ptr(),
            size_of_val(&inherited),
        )?;

        let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = child_in.0;
        startup.StartupInfo.hStdOutput = child_out.0;
        startup.StartupInfo.hStdError = sink.0;
        startup.lpAttributeList = attributes.list();

        let application = wide(path);
        let mut command_line = wide(format!("\"{}\"", path.display()));
        let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            CreateProcessW(
                application.as_ptr(),
                command_line.as_mut_ptr(),
                null(),
                null(),
                1,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW | CREATE_SUSPENDED,
                null(),
                null(),
                &startup.StartupInfo,
                &mut info,
            )
        };
        if ok == 0 {
            return Err(last());
        }
        let process = Owned(info.hProcess);
        let thread = Owned(info.hThread);
        if unsafe { AssignProcessToJobObject(job.0, process.0) } == 0 {
            let err = last();
            unsafe { TerminateProcess(process.0, 1) };
            return Err(err);
        }
        if unsafe { ResumeThread(thread.0) } == u32::MAX {
            let err = last();
            unsafe { TerminateJobObject(job.0, 1) };
            return Err(err);
        }
        drop((child_in, child_out, sink, thread));
        let stdin = unsafe { File::from_raw_handle(parent_in.take() as RawHandle) };
        let stdout = unsafe { File::from_raw_handle(parent_out.take() as RawHandle) };
        Ok(Launched {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            handle: Handle { job, process },
        })
    }
}
