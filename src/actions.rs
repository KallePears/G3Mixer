use std::io;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, VIRTUAL_KEY,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

pub const PLAY_PAUSE: u16 = 0xb3;
pub const NEXT_TRACK: u16 = 0xb0;
pub const PREVIOUS_TRACK: u16 = 0xb1;

fn extended(vk: u16) -> bool {
    matches!(vk, 0x21..=0x28 | 0x2d | 0x2e | 0x5b..=0x5d | 0x6f | 0x90 | 0xa3 | 0xa5..=0xb7)
}

fn key(vk: u16, up: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    if extended(vk) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

pub fn press(keys: &[u16]) -> io::Result<()> {
    if keys.is_empty() {
        return Ok(());
    }
    let inputs: Vec<INPUT> = keys
        .iter()
        .map(|&k| key(k, false))
        .chain(keys.iter().rev().map(|&k| key(k, true)))
        .collect();
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent as usize == inputs.len() {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub fn open(target: &str, on_error: impl FnOnce(String) + Send + 'static) {
    let target = target.trim().trim_matches('"').trim().to_string();
    if target.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let result = unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            ShellExecuteW(
                None,
                w!("open"),
                &HSTRING::from(&target),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        if result.0 as usize <= 32 {
            on_error(format!("Windows couldn't open {target}."));
        }
    });
}
