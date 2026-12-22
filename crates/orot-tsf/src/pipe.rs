//! Named Pipe 양 끝. 로그인 세션마다 이름이 다르고 같은 사용자만 열 수 있다.

use crate::protocol::MAX_MSG;
use std::ffi::c_void;
use std::time::{Duration, Instant};
use windows::core::{Owned, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    GetLastError, LocalFree, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_PIPE_BUSY,
    GENERIC_READ, GENERIC_WRITE, HANDLE, HLOCAL, WAIT_OBJECT_0,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING,
    SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
};
use windows::Win32::System::Pipes::{GetNamedPipeServerSessionId, WaitNamedPipeW};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentProcessId, OpenProcessToken, WaitForSingleObject,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

/// 조언 하나를 기다리는 최대 시간. 넘기면 친 그대로 확정한다.
const DEADLINE: Duration = Duration::from_millis(150);

fn session_id() -> Option<u32> {
    let mut id = 0;
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut id).ok()? };
    Some(id)
}

/// NUL로 끝나는 `\\.\pipe\orot-ime-7-<세션>`
pub fn name() -> Option<Vec<u16>> {
    Some(format!("\\\\.\\pipe\\orot-ime-7-{}\0", session_id()?).encode_utf16().collect())
}

/// 현재 사용자와 그 사용자의 AppContainer 앱(Win11 메모장 등)만 허용하는 보안 설명자.
/// 프로세스 수명 동안 쓰이므로 해제하지 않는다.
pub fn security_descriptor() -> windows::core::Result<PSECURITY_DESCRIPTOR> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let token = Owned::new(token);
        let mut buf = [0u64; 32]; // TOKEN_USER + 최대 길이 SID
        let mut len = 0;
        GetTokenInformation(
            *token,
            TokenUser,
            Some(buf.as_mut_ptr() as *mut c_void),
            std::mem::size_of_val(&buf) as u32,
            &mut len,
        )?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut sid = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut sid)?;
        let sid_text = sid.to_string();
        let _ = LocalFree(HLOCAL(sid.0 as *mut c_void));
        // ML;;NW;;;LW: 낮은 무결성으로 도는 샌드박스 앱도 쓸 수 있게 한다
        let sddl: Vec<u16> = format!(
            "D:P(A;;GA;;;{})(A;;GRGW;;;AC)S:(ML;;NW;;;LW)\0",
            sid_text.map_err(|_| windows::core::Error::from_win32())?
        )
        .encode_utf16()
        .collect();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )?;
        Ok(sd)
    }
}

pub enum CallError {
    /// 데몬이 떠 있지 않다
    NoDaemon,
    Failed,
}

fn remaining(end: Instant) -> u32 {
    end.saturating_duration_since(Instant::now()).as_millis() as u32
}

/// 시작한 overlapped I/O를 제한 시간까지 기다린다. 넘기면 취소가 끝난 것까지 확인하고 돌아온다
/// (커널이 스택 버퍼에 나중에 쓰지 못하게).
unsafe fn finish(
    h: HANDLE,
    ov: &OVERLAPPED,
    started: windows::core::Result<()>,
    end: Instant,
) -> Option<u32> {
    if started.is_err() && GetLastError() != ERROR_IO_PENDING {
        return None;
    }
    let mut n = 0;
    if WaitForSingleObject(ov.hEvent, remaining(end)) != WAIT_OBJECT_0 {
        let _ = CancelIoEx(h, Some(ov));
        let _ = GetOverlappedResult(h, ov, &mut n, true);
        return None;
    }
    GetOverlappedResult(h, ov, &mut n, false).ok()?;
    Some(n)
}

/// 요청 1줄을 보내고 응답 1줄을 받는다. 데몬이 멈춰 있어도 `DEADLINE` 안에 반드시 돌아온다.
pub fn call(line: &str) -> Result<String, CallError> {
    use CallError::{Failed, NoDaemon};
    let end = Instant::now() + DEADLINE;
    let name = name().ok_or(Failed)?;
    let name = PCWSTR(name.as_ptr());
    unsafe {
        let pipe = loop {
            match CreateFileW(
                name,
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                None,
            ) {
                Ok(h) => break Owned::new(h),
                Err(_) => match GetLastError() {
                    ERROR_FILE_NOT_FOUND => return Err(NoDaemon),
                    // 0은 "기본값만큼 대기"라는 뜻이라 1 이상을 넘긴다
                    ERROR_PIPE_BUSY if remaining(end) > 0 => {
                        let _ = WaitNamedPipeW(name, remaining(end).max(1));
                    }
                    _ => return Err(Failed),
                },
            }
        };
        // 다른 세션의 프로세스가 같은 이름을 선점했다면 키 입력을 넘기지 않는다
        let mut server = 0;
        GetNamedPipeServerSessionId(*pipe, &mut server).map_err(|_| Failed)?;
        if Some(server) != session_id() {
            return Err(Failed);
        }
        let event = Owned::new(CreateEventW(None, true, false, None).map_err(|_| Failed)?);

        let mut ov = OVERLAPPED {
            hEvent: *event,
            ..Default::default()
        };
        let started = WriteFile(*pipe, Some(line.as_bytes()), None, Some(&mut ov));
        if finish(*pipe, &ov, started, end) != Some(line.len() as u32) {
            return Err(Failed);
        }
        let mut buf = [0u8; MAX_MSG];
        let mut ov = OVERLAPPED {
            hEvent: *event,
            ..Default::default()
        };
        let started = ReadFile(*pipe, Some(&mut buf), None, Some(&mut ov));
        let n = finish(*pipe, &ov, started, end).ok_or(Failed)? as usize;
        String::from_utf8(buf[..n].to_vec()).map_err(|_| Failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows::Win32::System::Pipes::{CreateNamedPipeW, PIPE_TYPE_BYTE};

    /// 연결은 받지만 답하지 않는 데몬이 앱을 멈춰 세우면 안 된다.
    #[test]
    fn hung_or_missing_daemon_returns_quickly() {
        assert!(matches!(call("H\n"), Err(CallError::NoDaemon)));
        security_descriptor().expect("SDDL");
        let name = name().unwrap();
        let _hung = unsafe {
            Owned::new(CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE,
                1,
                4096,
                4096,
                0,
                None,
            ))
        };
        for _ in 0..2 {
            let start = Instant::now();
            assert!(matches!(call("H\n"), Err(CallError::Failed)));
            assert!(start.elapsed() < Duration::from_millis(600), "{:?}", start.elapsed());
        }
    }
}
