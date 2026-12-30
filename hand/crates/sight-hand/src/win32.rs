//! Real input on Windows through `SendInput`.
//!
//! The process is made per-monitor DPI aware, like the eye's screen capture, so pixel
//! coordinates mean the same thing to both.

use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, MapVirtualKeyW, SendInput, VkKeyScanW, INPUT, INPUT_0, INPUT_KEYBOARD,
    INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL,
    MOUSEINPUT, VK_BACK, VK_CAPITAL, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1,
    VK_HOME, VK_INSERT, VK_LEFT, VK_LWIN, VK_MENU, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT,
    VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowTextW, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

use crate::backend::{parse_combo, BackendError, Button, InputAction, InputBackend};
use crate::protocol::Point;

const WHEEL_DELTA: i32 = 120;
/// Pause after a typed character sent as a key press.
const CHAR_DELAY: std::time::Duration = std::time::Duration::from_millis(10);
/// Pause after one sent as a Unicode packet, which apps handle more slowly.
const PACKET_DELAY: std::time::Duration = std::time::Duration::from_millis(40);
/// Pause after moving the pointer before pressing a mouse button.
const CLICK_MOVE_SETTLE: std::time::Duration = std::time::Duration::from_millis(15);
/// Hold duration between mouse-down and mouse-up so Windows 11 UWP/Taskbar/Electron don't drop 0ms bursts.
const CLICK_HOLD: std::time::Duration = std::time::Duration::from_millis(25);
/// Gap between taps of a double-click.
const DOUBLE_CLICK_GAP: std::time::Duration = std::time::Duration::from_millis(45);

pub struct Win32Input;

impl Win32Input {
    pub fn new() -> Self {
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        Self
    }
}

impl Default for Win32Input {
    fn default() -> Self {
        Self::new()
    }
}

fn mouse(dx: i32, dy: i32, data: i32, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data as _,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn key(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan_code(vk, scan),
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send(inputs: &[INPUT]) -> Result<(), BackendError> {
    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        )
    };
    if sent as usize != inputs.len() {
        return Err(BackendError(format!(
            "SendInput sent {sent} of {} events (blocked by UIPI or another desktop?)",
            inputs.len()
        )));
    }
    Ok(())
}

/// The key's place on the keyboard, which a real key press carries too. Remote desktops (Parsec)
/// pass on only that, and every key sent without it was lost.
fn scan_code(vk: u16, scan: u16) -> u16 {
    const MAPVK_VK_TO_VSC: u32 = 0;
    if scan != 0 || vk == 0 {
        return scan;
    }
    unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u16 }
}

/// Absolute move to a virtual-desktop pixel, normalized to 0..=65535 as SendInput wants.
fn move_to(p: Point) -> Result<INPUT, BackendError> {
    let (vx, vy, vw, vh) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    if vw <= 1 || vh <= 1 {
        return Err(BackendError("no virtual desktop size".into()));
    }
    let x = p.x.round() as i32;
    let y = p.y.round() as i32;
    if x < vx || y < vy || x >= vx + vw || y >= vy + vh {
        return Err(BackendError(format!(
            "point ({x}, {y}) is outside the desktop ({vx}, {vy}, {vw}x{vh})"
        )));
    }
    let nx = ((x - vx) as i64 * 65535 / (vw - 1) as i64) as i32;
    let ny = ((y - vy) as i64 * 65535 / (vh - 1) as i64) as i32;
    Ok(mouse(
        nx,
        ny,
        0,
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
    ))
}

/// Virtual-key code for one part of a combo, and whether it's an extended key.
fn vk_for(name: &str) -> Option<(u16, bool)> {
    let vk = match name {
        "ctrl" => (VK_CONTROL, false),
        "shift" => (VK_SHIFT, false),
        "alt" => (VK_MENU, false),
        "win" => (VK_LWIN, true),
        "enter" => (VK_RETURN, false),
        "tab" => (VK_TAB, false),
        "esc" => (VK_ESCAPE, false),
        "space" => (VK_SPACE, false),
        "backspace" => (VK_BACK, false),
        "delete" => (VK_DELETE, true),
        "insert" => (VK_INSERT, true),
        "home" => (VK_HOME, true),
        "end" => (VK_END, true),
        "pageup" => (VK_PRIOR, true),
        "pagedown" => (VK_NEXT, true),
        "up" => (VK_UP, true),
        "down" => (VK_DOWN, true),
        "left" => (VK_LEFT, true),
        "right" => (VK_RIGHT, true),
        // the same keys on every layout (VK_OEM_PLUS and the like)
        "plus" | "=" => (0xBB, false),
        "," => (0xBC, false),
        "-" => (0xBD, false),
        "." => (0xBE, false),
        _ => {
            if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()) {
                if (1..=24).contains(&n) {
                    return Some((VK_F1 + n - 1, false));
                }
            }
            let mut chars = name.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            if c.is_ascii_alphanumeric() {
                (c.to_ascii_uppercase() as u16, false)
            } else {
                return None;
            }
        }
    };
    Some(vk)
}

/// The input events that type `ch`: its key (with Shift) when the keyboard layout has it,
/// otherwise a Unicode packet.
fn key_presses(ch: char, caps_lock: bool) -> Vec<INPUT> {
    if ch == '\n' {
        return vec![key(VK_RETURN, 0, 0), key(VK_RETURN, 0, KEYEVENTF_KEYUP)];
    }
    let mut buf = [0u16; 2];
    let units = ch.encode_utf16(&mut buf);
    if units.len() == 1 {
        let scan = unsafe { VkKeyScanW(units[0]) };
        if scan != -1 {
            let vk = (scan & 0xff) as u16;
            let mods = ((scan >> 8) & 0xff) as u8;
            // Ctrl or Alt needed (AltGr characters): a packet is safer than faking AltGr.
            if mods & 0b110 == 0 && vk != 0 {
                let mut shift = mods & 1 == 1;
                // Caps Lock flips the case of letters typed without Shift, and back with it.
                if caps_lock && ch.is_alphabetic() {
                    shift = !shift;
                }
                let mut v = Vec::with_capacity(4);
                if shift {
                    v.push(key(VK_SHIFT, 0, 0));
                }
                v.push(key(vk, 0, 0));
                v.push(key(vk, 0, KEYEVENTF_KEYUP));
                if shift {
                    v.push(key(VK_SHIFT, 0, KEYEVENTF_KEYUP));
                }
                return v;
            }
        }
    }
    let mut v = Vec::with_capacity(4);
    for unit in ch.encode_utf16(&mut buf) {
        v.push(key(0, *unit, KEYEVENTF_UNICODE));
    }
    for unit in ch.encode_utf16(&mut buf) {
        v.push(key(0, *unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
    }
    v
}

impl InputBackend for Win32Input {
    fn name(&self) -> &'static str {
        "win32"
    }

    fn is_dry_run(&self) -> bool {
        false
    }

    fn foreground_title(&self) -> Option<String> {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return None;
            }
            let mut buf = [0u16; 512];
            let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            (n >= 0).then(|| String::from_utf16_lossy(&buf[..n as usize]))
        }
    }

    fn send(&mut self, action: &InputAction) -> Result<(), BackendError> {
        match action {
            InputAction::Move { at } => send(&[move_to(*at)?]),
            InputAction::Click { at, button, count } => {
                let (down, up) = match button {
                    Button::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
                    Button::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
                };
                send(&[move_to(*at)?])?;
                std::thread::sleep(CLICK_MOVE_SETTLE);
                let taps = (*count).max(1);
                for i in 0..taps {
                    send(&[mouse(0, 0, 0, down)])?;
                    std::thread::sleep(CLICK_HOLD);
                    send(&[mouse(0, 0, 0, up)])?;
                    if i + 1 < taps {
                        std::thread::sleep(DOUBLE_CLICK_GAP);
                    }
                }
                Ok(())
            }
            InputAction::Type { text } => {
                // Characters on the keyboard layout go as real key presses (with Shift when
                // needed); only the rest (accents the layout lacks, emoji, CJK) go as Unicode
                // packets. Some apps (Notepad on Windows 11, seen live) read packet characters
                // late when busy and type the wrong ones ("version" came out "nnnnnnn").
                let caps = unsafe { GetKeyState(VK_CAPITAL as i32) } & 1 == 1;
                for ch in text.chars() {
                    let inputs = key_presses(ch, caps);
                    let packet = inputs
                        .first()
                        .is_some_and(|i| unsafe { i.Anonymous.ki.wVk } == 0);
                    send(&inputs)?;
                    std::thread::sleep(if packet { PACKET_DELAY } else { CHAR_DELAY });
                }
                Ok(())
            }
            InputAction::Key { combo } => {
                let parts = parse_combo(combo)?;
                let mut codes = Vec::with_capacity(parts.len());
                for p in &parts {
                    let code = vk_for(p)
                        .ok_or_else(|| BackendError(format!("unknown key '{p}' in '{combo}'")))?;
                    codes.push(code);
                }
                let mut inputs = Vec::with_capacity(codes.len() * 2);
                for &(vk, ext) in &codes {
                    inputs.push(key(vk, 0, if ext { KEYEVENTF_EXTENDEDKEY } else { 0 }));
                }
                for &(vk, ext) in codes.iter().rev() {
                    let flags = KEYEVENTF_KEYUP | if ext { KEYEVENTF_EXTENDEDKEY } else { 0 };
                    inputs.push(key(vk, 0, flags));
                }
                send(&inputs)
            }
            InputAction::Scroll { at, notches } => {
                let mut inputs = Vec::new();
                if let Some(p) = at {
                    inputs.push(move_to(*p)?);
                }
                inputs.push(mouse(0, 0, notches * WHEEL_DELTA, MOUSEEVENTF_WHEEL));
                send(&inputs)
            }
            InputAction::Drag { from, to } => {
                send(&[move_to(*from)?, mouse(0, 0, 0, MOUSEEVENTF_LEFTDOWN)])?;
                let steps = 8;
                for i in 1..=steps {
                    let t = i as f32 / steps as f32;
                    let p = Point {
                        x: from.x + (to.x - from.x) * t,
                        y: from.y + (to.y - from.y) * t,
                    };
                    std::thread::sleep(std::time::Duration::from_millis(15));
                    send(&[move_to(p)?])?;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
                send(&[mouse(0, 0, 0, MOUSEEVENTF_LEFTUP)])
            }
        }
    }

    fn kill_switch_tripped(&self) -> bool {
        if std::env::var("HAND_CORNER_KILLSWITCH").ok().as_deref() == Some("0") {
            return false;
        }
        let mut pt = POINT { x: 1, y: 1 };
        let ok = unsafe { GetCursorPos(&mut pt) };
        if ok == 0 {
            return false;
        }
        let min_x = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let min_y = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        pt.x <= min_x && pt.y <= min_y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_carry_their_place_on_the_keyboard() {
        assert_eq!(scan_code(VK_RETURN, 0), 0x1c);
        assert_ne!(scan_code(b'P' as u16, 0), 0);
        // a character without a key keeps its own code
        assert_eq!(scan_code(0, 0x20ac), 0x20ac);
    }
}
