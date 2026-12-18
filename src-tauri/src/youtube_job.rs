use std::io;
use std::mem::{size_of, size_of_val};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use tokio::process::{Child, Command};
use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
        },
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        },
        Threading::{
            OpenThread, ResumeThread, CREATE_NO_WINDOW, CREATE_SUSPENDED, THREAD_SUSPEND_RESUME,
        },
    },
};

fn owned(raw: HANDLE) -> io::Result<OwnedHandle> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

// The packaged extractor can start a worker and a JS runtime. Put it in the job
// before its first instruction so cancelling cannot orphan those descendants.
pub(super) fn spawn(command: &mut Command) -> io::Result<(OwnedHandle, Child)> {
    unsafe {
        let job = owned(CreateJobObjectW(std::ptr::null(), std::ptr::null()))?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of_val(&limits) as u32,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let child = command
            .kill_on_drop(true)
            .creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED)
            .spawn()?;
        let process = child
            .raw_handle()
            .ok_or_else(|| io::Error::other("Missing extractor handle"))?;
        if AssignProcessToJobObject(job.as_raw_handle(), process) == 0 {
            return Err(io::Error::last_os_error());
        }
        let snapshot = owned(CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0))?;
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut valid = Thread32First(snapshot.as_raw_handle(), &mut entry);
        while valid != 0 {
            if Some(entry.th32OwnerProcessID) == child.id() {
                let thread = owned(OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID))?;
                if ResumeThread(thread.as_raw_handle()) == u32::MAX {
                    return Err(io::Error::last_os_error());
                }
                return Ok((job, child));
            }
            valid = Thread32Next(snapshot.as_raw_handle(), &mut entry);
        }
        Err(io::Error::other("Missing extractor thread"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, BufReader};
    use windows_sys::Win32::{
        Foundation::WAIT_OBJECT_0,
        System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
    };

    #[tokio::test]
    async fn closing_extractor_job_terminates_worker_descendants() {
        let system =
            std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let mut shell = Command::new(system.join("cmd.exe"));
        shell.raw_arg(r#"/d /c powershell.exe -NoProfile -NonInteractive -Command "Write-Output $PID; Start-Sleep -Seconds 30""#)
            .stdin(Stdio::null()).stdout(Stdio::piped());
        let (job, mut parent) = spawn(&mut shell).unwrap();
        let mut lines = BufReader::new(parent.stdout.take().unwrap()).lines();
        let line = tokio::time::timeout(Duration::from_secs(15), lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let worker: u32 = line.trim().parse().unwrap();
        assert_ne!(parent.id(), Some(worker));
        let process = owned(unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, worker) }).unwrap();
        drop(job);
        assert_eq!(
            unsafe { WaitForSingleObject(process.as_raw_handle(), 4000) },
            WAIT_OBJECT_0
        );
        tokio::time::timeout(Duration::from_secs(4), parent.wait()).await.unwrap().unwrap();
    }
}
