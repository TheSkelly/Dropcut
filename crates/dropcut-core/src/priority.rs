//! Gaming mode: keep DropCut's heavy work out of the way of a game.
//!
//! Three levers, all applied by the app when Gaming mode is on:
//! * the DropCut process (and the ffmpeg it starts) runs below normal
//!   priority, so the OS always schedules the game first;
//! * transcription and exports use a capped number of CPU threads;
//! * transcription runs on the CPU, leaving the graphics card to the game
//!   (exports still use the GPU's separate video-encoder chip, NVENC or
//!   VideoToolbox, which barely affects games).

use std::process::Command;

/// CPU threads DropCut may use in Gaming mode: a quarter of the machine,
/// at least 2 so work still finishes.
pub fn gaming_threads() -> usize {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    (cores / 4).max(2).min(cores)
}

/// Lower (or restore) this process's scheduling priority. Returns whether
/// the change took effect.
///
/// On Windows this is fully reversible. On macOS and Linux an ordinary
/// program may lower its priority but not raise it again, so turning Gaming
/// mode off there takes effect the next time DropCut starts.
pub fn set_process_low_priority(low: bool) -> bool {
    imp::set_process_low_priority(low)
}

/// Make a child process (ffmpeg) start at low priority.
pub(crate) fn lower_child_priority(cmd: &mut Command) {
    imp::lower_child_priority(cmd)
}

#[cfg(windows)]
mod imp {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, SetPriorityClass, BELOW_NORMAL_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS,
    };

    /// Must match media.rs: creation_flags replaces earlier flags, so the
    /// no-console flag is repeated here.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    pub fn set_process_low_priority(low: bool) -> bool {
        let class = if low { BELOW_NORMAL_PRIORITY_CLASS } else { NORMAL_PRIORITY_CLASS };
        // SAFETY: GetCurrentProcess returns a pseudo-handle that needs no closing.
        unsafe { SetPriorityClass(GetCurrentProcess(), class) != 0 }
    }

    pub fn lower_child_priority(cmd: &mut Command) {
        cmd.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
    }
}

#[cfg(unix)]
mod imp {
    use std::os::unix::process::CommandExt;
    use std::process::Command;

    /// "nice" level for background work: 10 is the usual "be polite" value.
    const LOW_NICE: libc::c_int = 10;

    pub fn set_process_low_priority(low: bool) -> bool {
        let target = if low { LOW_NICE } else { 0 };
        // SAFETY: setpriority on our own process (who = 0) has no memory effects.
        unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, target) == 0 }
    }

    pub fn lower_child_priority(cmd: &mut Command) {
        // SAFETY: setpriority is async-signal-safe, as pre_exec requires.
        unsafe {
            cmd.pre_exec(|| {
                libc::setpriority(libc::PRIO_PROCESS, 0, LOW_NICE);
                Ok(())
            });
        }
    }
}

#[cfg(not(any(windows, unix)))]
mod imp {
    pub fn set_process_low_priority(_low: bool) -> bool {
        false
    }
    pub fn lower_child_priority(_cmd: &mut std::process::Command) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaming_threads_is_a_small_share() {
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        let t = gaming_threads();
        assert!(t >= 1 && t <= cores);
        assert!(t <= (cores / 4).max(2));
    }

    #[cfg(unix)]
    #[test]
    fn child_runs_at_lower_priority() {
        // `ps` reports the nice level the same way on Linux and macOS
        // (bare `nice` prints it on Linux but errors on macOS).
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "ps -o nice= -p $$"]);
        lower_child_priority(&mut cmd);
        let out = cmd.output().expect("run sh");
        let nice: i32 = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap();
        assert!(nice >= 10, "child nice level {nice}");
    }
}
