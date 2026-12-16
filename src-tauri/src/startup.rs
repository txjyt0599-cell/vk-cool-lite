//! Windows logon startup as a per-user scheduled task (highest privileges).
//! Enabling or disabling needs UAC once; the helper is this same executable.

use std::ffi::OsString;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::time::Duration;

type State = Result<bool, &'static str>;

const TASK_NAME: &str = "VK-Cool-Lite.AdminStartup";
const HELPER_ON: &str = "--admin-startup-enable";
const HELPER_OFF: &str = "--admin-startup-disable";
const CONFLICT: &str = "同名登录启动任务不匹配，未作更改";
const READ_ERROR: &str = "无法读取登录启动任务";
const WRITE_ERROR: &str = "无法更改登录启动任务";

/// True if this process was started as the elevated startup helper.
pub(crate) fn helper_action(args: impl Iterator<Item = OsString>) -> Option<bool> {
    let mut action = None;
    for arg in args {
        if arg == HELPER_ON {
            action = Some(true);
        } else if arg == HELPER_OFF {
            action = Some(false);
        }
    }
    action
}

pub(crate) fn start_silent(args: impl Iterator<Item = OsString>) -> bool {
    args.into_iter().any(|arg| arg == "--silent")
}

fn state_code(code: Option<i32>) -> State {
    match code {
        Some(1) => Ok(true),
        Some(0) => Ok(false),
        Some(2) => Err(CONFLICT),
        _ => Err(READ_ERROR),
    }
}

const STATE_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$name = $env:VK_COOL_LITE_TASK
$exe = $env:VK_COOL_LITE_EXE
try { $t = Get-ScheduledTask -TaskName $name -ErrorAction Stop } catch { exit 0 }
if ($null -eq $t) { exit 0 }
try {
    if (-not $t.Settings.Enabled) { exit 2 }
    $match = $false
    foreach ($a in @($t.Actions)) {
        if ($a.Execute -eq $exe -and $a.Arguments -eq '--silent') { $match = $true }
    }
    if (-not $match) { exit 2 }
    if ($t.Principal.RunLevel -ne 'Highest') { exit 2 }
    $u = [string]$t.Principal.UserId
    $me = [string]$env:USERNAME
    if (-not ($u -eq $me -or $u.EndsWith('\' + $me))) { exit 2 }
    $logon = $false
    foreach ($tr in @($t.Triggers)) {
        if ($tr.CimClass.CimClassName -eq 'MSFT_TaskLogonTrigger' -and $tr.Enabled) { $logon = $true }
    }
    if (-not $logon) { exit 2 }
    exit 1
} catch { exit 3 }
"#;

const CREATE_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$name = $env:VK_COOL_LITE_TASK
$exe = $env:VK_COOL_LITE_EXE
$user = [System.Security.Principal.WindowsIdentity]::GetCurrent().Name
$act = New-ScheduledTaskAction -Execute $exe -Argument '--silent' -WorkingDirectory (Split-Path -Parent $exe)
$trg = New-ScheduledTaskTrigger -AtLogOn -User $user
$prn = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Highest
$set = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew
Register-ScheduledTask -TaskName $name -Action $act -Trigger $trg -Principal $prn -Settings $set -Description 'VK-Cool Lite admin login startup' -Force | Out-Null
Remove-ItemProperty -Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name $name -ErrorAction SilentlyContinue
"#;

const REMOVE_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
Unregister-ScheduledTask -TaskName $env:VK_COOL_LITE_TASK -Confirm:$false
Remove-ItemProperty -Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name $env:VK_COOL_LITE_TASK -ErrorAction SilentlyContinue
"#;

fn run_powershell(exe: &str, script: &str) -> Option<i32> {
    let root = std::env::var_os("SystemRoot")?;
    let powershell = std::path::Path::new(&root)
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    Command::new(powershell)
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", script])
        .env("VK_COOL_LITE_TASK", TASK_NAME)
        .env("VK_COOL_LITE_EXE", exe)
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .status()
        .ok()?
        .code()
}

fn task_state(exe: &str) -> State {
    state_code(run_powershell(exe, STATE_SCRIPT))
}

pub(crate) fn run_helper(enabled: bool) -> State {
    let exe = std::env::current_exe().map_err(|_| "无法获取程序路径")?;
    let exe = exe.to_string_lossy().into_owned();
    apply_change(&exe, enabled)
}

fn apply_change(exe: &str, enable: bool) -> State {
    let current = task_state(exe)?;
    if current == enable {
        return Ok(current);
    }
    let script = if enable { CREATE_SCRIPT } else { REMOVE_SCRIPT };
    match run_powershell(exe, script) {
        Some(0) => {}
        _ => return Err(WRITE_ERROR),
    }
    let actual = task_state(exe)?;
    if actual == enable {
        Ok(actual)
    } else {
        Err("启动项更改未生效")
    }
}

pub(crate) fn admin_startup(desired: Option<bool>) -> State {
    let exe = std::env::current_exe().map_err(|_| "无法获取程序路径")?;
    let exe = exe.to_string_lossy().into_owned();
    let current = task_state(&exe)?;
    let Some(enable) = desired else {
        return Ok(current);
    };
    if current == enable {
        return Ok(current);
    }
    if super::telemetry::is_elevated() {
        return apply_change(&exe, enable);
    }
    if super::telemetry::runas_current(if enable { HELPER_ON } else { HELPER_OFF }).is_err() {
        return Err("用户取消了管理员授权或启动失败");
    }
    std::thread::sleep(Duration::from_millis(600));
    for _ in 0..80 {
        if task_state(&exe) == Ok(enable) {
            return Ok(enable);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Err("启动项更改未生效")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_actions_are_explicit() {
        assert_eq!(helper_action([HELPER_ON.into()].into_iter()), Some(true));
        assert_eq!(helper_action([HELPER_OFF.into()].into_iter()), Some(false));
        assert_eq!(helper_action(["--silent".into()].into_iter()), None);
    }

    #[test]
    fn only_silent_hides_window() {
        assert!(start_silent(["--silent".into()].into_iter()));
        assert!(!start_silent(["--wait-handoff".into()].into_iter()));
        assert!(!start_silent(std::iter::empty()));
    }

    #[test]
    fn state_codes_are_distinct() {
        assert_eq!(state_code(Some(1)), Ok(true));
        assert_eq!(state_code(Some(0)), Ok(false));
        assert_eq!(state_code(Some(2)), Err(CONFLICT));
        assert_eq!(state_code(None), Err(READ_ERROR));
    }
}
