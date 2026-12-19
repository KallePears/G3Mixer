use std::io;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HANDLE, WIN32_ERROR,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SAM_FLAGS, REG_SZ,
};
use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};

const ARENA: &str = "maonoarena.exe";
const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("G3 Mixer");

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn check(status: WIN32_ERROR) -> io::Result<()> {
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status.0 as i32))
    }
}

fn arena_pids() -> Vec<u32> {
    let mut pids = Vec::new();
    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return pids;
    };
    let snap = Handle(snap);
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut more = unsafe { Process32FirstW(snap.0, &mut entry) }.is_ok();
    while more {
        let name = &entry.szExeFile;
        let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        if String::from_utf16_lossy(&name[..len]).eq_ignore_ascii_case(ARENA) {
            pids.push(entry.th32ProcessID);
        }
        more = unsafe { Process32NextW(snap.0, &mut entry) }.is_ok();
    }
    pids
}

pub fn arena_running() -> bool {
    !arena_pids().is_empty()
}

pub fn close_arena() {
    for pid in arena_pids() {
        if let Ok(process) = unsafe { OpenProcess(PROCESS_TERMINATE, false, pid) } {
            let process = Handle(process);
            unsafe {
                let _ = TerminateProcess(process.0, 0);
            }
        }
    }
}

fn run_key(access: REG_SAM_FLAGS) -> io::Result<Key> {
    let mut key = HKEY::default();
    check(unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, access, &mut key) })?;
    Ok(Key(key))
}

pub fn launch_at_login() -> bool {
    run_key(KEY_QUERY_VALUE).is_ok_and(|key| {
        (unsafe { RegQueryValueExW(key.0, RUN_VALUE, None, None, None, None) }) == ERROR_SUCCESS
    })
}

pub fn set_launch_at_login(on: bool) -> io::Result<()> {
    let key = run_key(KEY_SET_VALUE)?;
    if !on {
        return match unsafe { RegDeleteValueW(key.0, RUN_VALUE) } {
            ERROR_FILE_NOT_FOUND => Ok(()),
            status => check(status),
        };
    }
    let command = format!("\"{}\" --hidden", std::env::current_exe()?.display());
    let data: Vec<u8> = command
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    check(unsafe { RegSetValueExW(key.0, RUN_VALUE, None, REG_SZ, Some(&data)) })
}
