//! 子进程统一入口：Windows 上加 CREATE_NO_WINDOW，避免 GUI 应用
//! 调用 ffprobe/ffmpeg/explorer/rundll32 等时闪出控制台黑框。
//! 所有子进程都必须经这里创建，不要直接 Command::new。

use std::ffi::OsStr;
use std::process::Command;

/// CREATE_NO_WINDOW（winbase.h）：不为子进程创建控制台窗口。
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn command<S: AsRef<OsStr>>(program: S) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_runs() {
        #[cfg(windows)]
        let out = command("cmd").args(["/C", "echo", "ok"]).output();
        #[cfg(not(windows))]
        let out = command("echo").arg("ok").output();
        let out = out.expect("子进程应能启动");
        assert!(out.status.success());
        assert!(String::from_utf8_lossy(&out.stdout).contains("ok"));
    }
}
