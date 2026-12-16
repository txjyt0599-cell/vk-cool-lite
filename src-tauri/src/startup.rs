//! Only an explicit switch change may modify this user's Run value.
use std::ffi::{c_void, OsString};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::ptr::{null, null_mut};

const REQUEST: &str = "--request-admin-startup";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "VK-Cool-Lite.AdminStartup";
const CONFLICT: &str = "同名启动项不匹配，未作更改";
const READ_ERROR: &str = "无法读取登录启动项";
const WRITE_ERROR: &str = "无法更改登录启动项";
const TASK_ERROR: &str = "无法核实旧版登录任务";

type State = Result<bool, &'static str>;

/// None means exit before taking the mutex, even on cancellation or launch failure.
pub(crate) fn launch_mode(
    args: impl Iterator<Item = OsString>,
    elevated: impl FnOnce() -> bool,
    request: impl FnOnce() -> Result<(), String>,
) -> Option<bool> {
    let mut silent = false;
    let mut login = false;
    for arg in args {
        silent |= arg == "--silent";
        login |= arg == REQUEST;
    }
    if login && !elevated() {
        let _ = request();
        return None;
    }
    Some(login || silent)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn command(exe: &Path) -> Result<Vec<u16>, &'static str> {
    let path = exe.to_str().ok_or("程序路径无效")?;
    if !exe.is_absolute() || path.contains(['"', '\0']) {
        return Err("程序路径无效");
    }
    let cmd = wide(&format!(r#""{path}" {REQUEST}"#));
    if cmd.len() > 260 {
        return Err("程序路径过长，无法设置登录启动");
    }
    Ok(cmd)
}

// The original installer used a root-level logon task. Only inspect that task;
// do not interpret access errors as absence, run it, or change it.
fn legacy_task() -> State {
    const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$s = New-Object -ComObject Schedule.Service
$s.Connect()
$folder = $s.GetFolder('\')
try { $t = $folder.GetTask('VK-Cool-Lite') } catch {
 if ($_.Exception.GetBaseException().HResult -eq -2147024894) { exit 0 }
 exit 1
}
if ($t.Enabled) {
 $d = $t.Definition
 foreach ($a in $d.Actions) {
 if ($a.Type -eq 0 -and [IO.Path]::GetFileName($a.Path.Trim('"')) -eq 'vk-cool-lite.exe') {
 foreach ($trigger in $d.Triggers) {
 if ($trigger.Type -eq 9 -and $trigger.Enabled) { exit 2 }
 }
 }
 }
}
exit 0
"#;
    let mut dir = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(dir.as_mut_ptr(), dir.len() as u32) } as usize;
    if len == 0 || len >= dir.len() {
        return Err(TASK_ERROR);
    }
    let system = String::from_utf16(&dir[..len]).map_err(|_| TASK_ERROR)?;
    let code = Command::new(Path::new(&system).join(r"WindowsPowerShell\v1.0\powershell.exe"))
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            SCRIPT,
        ])
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .status()
        .map_err(|_| TASK_ERROR)?
        .code();
    match code {
        Some(0) => Ok(false),
        Some(2) => Ok(true),
        _ => Err(TASK_ERROR),
    }
}

type Handle = *mut c_void;
const HKCU: Handle = -2147483647isize as Handle;
const REG_SZ: u32 = 1;
const NOT_FOUND: i32 = 2;

#[link(name = "kernel32")]
extern "system" {
    fn GetSystemDirectoryW(buf: *mut u16, len: u32) -> u32;
}

#[link(name = "advapi32")]
extern "system" {
    fn RegOpenKeyExW(
        root: Handle,
        path: *const u16,
        options: u32,
        access: u32,
        key: *mut Handle,
    ) -> i32;
    fn RegCreateKeyTransactedW(
        root: Handle,
        path: *const u16,
        reserved: u32,
        class: *mut u16,
        options: u32,
        access: u32,
        security: Handle,
        key: *mut Handle,
        disposition: *mut u32,
        transaction: Handle,
        extended: Handle,
    ) -> i32;
    fn RegQueryValueExW(
        key: Handle,
        name: *const u16,
        reserved: *mut u32,
        kind: *mut u32,
        data: *mut u8,
        bytes: *mut u32,
    ) -> i32;
    fn RegSetValueExW(
        key: Handle,
        name: *const u16,
        reserved: u32,
        kind: u32,
        data: *const u8,
        bytes: u32,
    ) -> i32;
    fn RegDeleteValueW(key: Handle, name: *const u16) -> i32;
    fn RegCloseKey(key: Handle) -> i32;
}

#[link(name = "ktmw32")]
extern "system" {
    fn CreateTransaction(
        attributes: Handle,
        guid: Handle,
        options: u32,
        level: u32,
        flags: u32,
        timeout: u32,
        description: *const u16,
    ) -> Handle;
    fn CommitTransaction(transaction: Handle) -> i32;
}

struct Key(Handle);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}

fn classify(status: i32, kind: u32, bytes: u32, data: &[u16], expected: &[u16]) -> State {
    match status {
        NOT_FOUND => Ok(false),
        0 if kind == REG_SZ
            && bytes as usize == std::mem::size_of_val(expected)
            && data == expected =>
        {
            Ok(true)
        }
        0 | 234 => Err(CONFLICT), // ERROR_MORE_DATA also means a different value
        _ => Err(READ_ERROR),
    }
}

impl Key {
    fn matches(&self, expected: &[u16]) -> State {
        let mut data = vec![0u16; expected.len()];
        let mut bytes = std::mem::size_of_val(expected) as u32;
        let mut kind = 0;
        let status = unsafe {
            RegQueryValueExW(
                self.0,
                wide(NAME).as_ptr(),
                null_mut(),
                &mut kind,
                data.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        classify(status, kind, bytes, &data, expected)
    }
}

fn read(expected: &[u16]) -> State {
    let mut key = null_mut();
    match unsafe { RegOpenKeyExW(HKCU, wide(RUN).as_ptr(), 0, 1, &mut key) } {
        NOT_FOUND => Ok(false),
        0 => Key(key).matches(expected),
        _ => Err(READ_ERROR),
    }
}

// Recheck inside the transaction so a concurrent replacement cannot be blindly
// deleted or overwritten. Closing an uncommitted transaction rolls it back.
fn change(expected: &[u16], enable: bool) -> Result<(), &'static str> {
    let raw = unsafe { CreateTransaction(null_mut(), null_mut(), 0, 0, 0, 0, null()) };
    if raw.is_null() || raw as isize == -1 {
        return Err(WRITE_ERROR);
    }
    let tx = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut key = null_mut();
    let status = unsafe {
        RegCreateKeyTransactedW(
            HKCU,
            wide(RUN).as_ptr(),
            0,
            null_mut(),
            0,
            3,
            null_mut(),
            &mut key,
            null_mut(),
            tx.as_raw_handle(),
            null_mut(),
        )
    };
    if status != 0 {
        return Err(WRITE_ERROR);
    }
    let key = Key(key);
    if key.matches(expected)? == enable {
        return Ok(());
    }
    let name = wide(NAME);
    let status = unsafe {
        if enable {
            RegSetValueExW(
                key.0,
                name.as_ptr(),
                0,
                REG_SZ,
                expected.as_ptr().cast(),
                std::mem::size_of_val(expected) as u32,
            )
        } else {
            RegDeleteValueW(key.0, name.as_ptr())
        }
    };
    drop(key);
    if status != 0 || unsafe { CommitTransaction(tx.as_raw_handle()) } == 0 {
        return Err(WRITE_ERROR);
    }
    Ok(())
}

fn apply(
    desired: Option<bool>,
    read_state: impl Fn() -> State,
    legacy: impl FnOnce() -> State,
    update: impl FnOnce(bool) -> Result<(), &'static str>,
) -> State {
    let current = read_state()?;
    let Some(enable) = desired else {
        return Ok(current);
    };
    if current == enable {
        return Ok(current);
    }
    if enable && legacy()? {
        return Err("请先停用旧版 VK-Cool-Lite 登录任务");
    }
    update(enable)?;
    let actual = read_state()?;
    if actual != enable {
        return Err("启动项更改未生效");
    }
    Ok(actual)
}

pub(crate) fn admin_startup(desired: Option<bool>) -> State {
    let exe = std::env::current_exe().map_err(|_| "无法获取程序路径")?;
    let expected = command(&exe)?;
    apply(
        desired,
        || read(&expected),
        legacy_task,
        |enable| change(&expected, enable),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn current_exe_is_quoted_and_length_checked() {
        let cmd = command(Path::new(r"C:\水冷 A\vk.exe")).unwrap();
        assert_eq!(cmd, wide(r#""C:\水冷 A\vk.exe" --request-admin-startup"#));
        assert!(command(Path::new("relative.exe")).is_err());
        assert!(command(Path::new(&format!("C:\\{}.exe", "a".repeat(260)))).is_err());
    }

    #[test]
    fn strict_type_size_and_contents() {
        let data = wide("abc");
        assert_eq!(classify(0, 1, 8, &data, &data), Ok(true));
        assert_eq!(classify(2, 0, 0, &data, &data), Ok(false));
        for (status, kind, size) in [(0, 2, 8), (0, 1, 7), (234, 1, 40), (5, 0, 0)] {
            assert!(classify(status, kind, size, &data, &data).is_err());
        }
        assert_eq!(classify(0, 1, 8, &wide("xyz"), &data), Err(CONFLICT));
    }

    #[test]
    fn conflicts_never_mutate() {
        for desired in [None, Some(true), Some(false)] {
            assert_eq!(
                apply(desired, || Err(CONFLICT), || panic!(), |_| panic!()),
                Err(CONFLICT)
            );
        }
    }

    #[test]
    fn legacy_or_unknown_blocks_enable() {
        for task in [Ok(true), Err(TASK_ERROR)] {
            assert!(apply(Some(true), || Ok(false), || task, |_| panic!()).is_err());
        }
    }

    #[test]
    fn opt_in_and_verify_after_change() {
        let state = Cell::new(false);
        let get = || Ok(state.get());
        assert_eq!(apply(None, get, || panic!(), |_| panic!()), Ok(false));
        assert_eq!(
            apply(Some(false), get, || panic!(), |_| panic!()),
            Ok(false)
        );
        assert!(apply(Some(true), get, || Ok(false), |_| Ok(())).is_err());
        let set = |v| {
            state.set(v);
            Ok(())
        };
        assert_eq!(apply(Some(true), get, || Ok(false), set), Ok(true));
        assert_eq!(apply(Some(false), get, || panic!(), set), Ok(false));
    }

    #[test]
    fn parent_always_exits_after_one_request() {
        for result in [Ok(()), Err(String::from("取消"))] {
            let called = Cell::new(false);
            let args = [REQUEST, REQUEST, "--silent"].into_iter().map(Into::into);
            assert_eq!(
                launch_mode(
                    args,
                    || false,
                    || {
                        called.set(true);
                        result
                    }
                ),
                None
            );
            assert!(called.get());
        }
    }

    #[test]
    fn silent_child_never_requests_again() {
        for (arg, admin, silent) in [
            (REQUEST, true, true),
            ("--silent", false, true),
            ("--silent", true, true),
            ("--wait-handoff", true, false),
        ] {
            assert_eq!(
                launch_mode([arg.into()].into_iter(), || admin, || panic!()),
                Some(silent)
            );
        }
    }
}
