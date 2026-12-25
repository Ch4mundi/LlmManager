//! Questions to macOS about its memory and its heat, and a request not to fall asleep.
//!
//! The only place with `unsafe` code of its own. The window asks every two seconds, and starting
//! `sysctl` and `vm_stat` each time would cost about a thousand times more than these calls. They
//! only read, need no special rights, and answer in binary form, so there is no text whose
//! decimal point could be a comma.
#![allow(unsafe_code)]

use std::any::Any;
use std::ffi::{CStr, c_void};
use std::io;
use std::mem::{self, MaybeUninit};
use std::path::PathBuf;
use std::ptr;
use std::sync::LazyLock;

use objc2::rc::autoreleasepool;
use objc2_foundation::{
    NSActivityOptions, NSProcessInfo, NSProcessInfoThermalState as ThermalState, NSString,
};

/// Pages of memory by what they are used for. Every page is counted once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pages {
    /// With the ones that were read ahead from a file
    pub free: u64,
    /// Read ahead from a file. Part of both `free` and `files`
    pub speculative: u64,
    /// Contents of files, which can be read again at any time
    pub files: u64,
    /// Memory of programs, which would have to be compressed or written to the SSD
    pub programs: u64,
    /// Part of `programs` that macOS may simply throw away
    pub purgeable: u64,
    /// Can neither be moved nor thrown away: the kernel, and what the GPU uses
    pub wired: u64,
    /// Used by what is already compressed
    pub compressor: u64,
}

/// What one process uses, in bytes
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessMemory {
    /// What Activity Monitor and `footprint` show. **Without** the files that are mapped, and
    /// those are the weights of llama-server.
    pub footprint: u64,
    /// What is in memory at the moment, with mapped files
    pub resident: u64,
}

/// The raw value of a `sysctl`. Empty if macOS does not know the name.
fn sysctl(name: &CStr) -> io::Result<Vec<u8>> {
    let mut buffer = [0_u8; 64];
    let mut length = buffer.len();
    // SAFETY: `name` ends with a zero, and the kernel writes at most `length` bytes into `buffer`
    // and stores there how many it has written. Without a new value, nothing is changed.
    let result = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            buffer.as_mut_ptr().cast::<c_void>(),
            &raw mut length,
            ptr::null_mut(),
            0,
        )
    };
    if result == 0 {
        return Ok(buffer[..length.min(buffer.len())].to_vec());
    }
    match io::Error::last_os_error() {
        error if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        error => Err(error),
    }
}

/// `None` if macOS does not know the name, or if the value is not a number.
pub fn number(name: &CStr) -> io::Result<Option<u64>> {
    Ok(parse_number(&sysctl(name)?))
}

/// The kernel has numbers with 32 and with 64 bits. A negative one says nothing here.
fn parse_number(bytes: &[u8]) -> Option<u64> {
    if let Ok(bytes) = bytes.try_into() {
        return u64::try_from(i64::from_ne_bytes(bytes)).ok();
    }
    let bytes = bytes.try_into().ok()?;
    u64::try_from(i32::from_ne_bytes(bytes)).ok()
}

/// Total and used bytes of the swap files
pub fn swap() -> io::Result<Option<(u64, u64)>> {
    Ok(parse_swap(&sysctl(c"vm.swapusage")?))
}

/// The struct `xsw_usage`: total, available and used bytes, the page size, and a flag.
fn parse_swap(bytes: &[u8]) -> Option<(u64, u64)> {
    if bytes.len() != size_of::<libc::xsw_usage>() {
        return None;
    }
    let number = |at: usize| {
        let bytes = bytes.get(at..at + 8)?;
        bytes.try_into().ok().map(u64::from_ne_bytes)
    };
    let (total, available, used) = (number(0)?, number(8)?, number(16)?);
    // Another layout of a later macOS would not add up.
    (available.checked_add(used) == Some(total)).then_some((total, used))
}

/// The same counters as in `vm_stat`
pub fn pages() -> Option<Pages> {
    // Every question for the port gives the process one more right to it, so it is asked once.
    static HOST: LazyLock<libc::mach_port_t> = LazyLock::new(|| {
        #[allow(deprecated, reason = "one call is no reason for another crate")]
        // SAFETY: has no arguments and cannot fail.
        unsafe {
            libc::mach_host_self()
        }
    });
    let mut counters = MaybeUninit::<libc::vm_statistics64>::zeroed();
    let mut count = libc::HOST_VM_INFO64_COUNT;
    // SAFETY: `count` is the size of `counters` in the unit that the kernel expects, and it
    // writes at most that much.
    let result = unsafe {
        libc::host_statistics64(
            *HOST,
            libc::HOST_VM_INFO64,
            counters.as_mut_ptr().cast(),
            &raw mut count,
        )
    };
    if result != libc::KERN_SUCCESS {
        return None;
    }
    // SAFETY: only has numbers, for which zeros are valid, also where the kernel wrote nothing.
    let counters = unsafe { counters.assume_init() };
    Some(Pages {
        free: counters.free_count.into(),
        speculative: counters.speculative_count.into(),
        files: counters.external_page_count.into(),
        programs: counters.internal_page_count.into(),
        purgeable: counters.purgeable_count.into(),
        wired: counters.wire_count.into(),
        compressor: counters.compressor_page_count.into(),
    })
}

/// `None` if there is no such process, or if it belongs to somebody else.
pub fn process(pid: u32) -> Option<ProcessMemory> {
    let pid = libc::c_int::try_from(pid).ok()?;
    let mut info = MaybeUninit::<libc::rusage_info_v4>::zeroed();
    // SAFETY: the kernel writes one `rusage_info_v4`, as this flavor says. The odd type of the
    // pointer is the one in the header of macOS.
    let result =
        unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, info.as_mut_ptr().cast()) };
    if result != 0 {
        return None;
    }
    // SAFETY: only has numbers, for which zeros are valid.
    let info = unsafe { info.assume_init() };
    Some(ProcessMemory {
        footprint: info.ri_phys_footprint,
        resident: info.ri_resident_size,
    })
}

/// All processes with their programs. Processes of others have no path.
pub fn programs() -> Vec<(u32, PathBuf)> {
    // SAFETY: without a buffer, the call only says how many processes there are.
    let count = unsafe { libc::proc_listallpids(ptr::null_mut(), 0) };
    // Some more, because new ones can start in between.
    let mut pids = vec![0_i32; usize::try_from(count).unwrap_or(0) + 64];
    let bytes = libc::c_int::try_from(mem::size_of_val(&pids[..])).unwrap_or(0);
    // SAFETY: the kernel writes at most `bytes` bytes into `pids`.
    let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    pids.truncate(usize::try_from(count).unwrap_or(0));
    pids.into_iter()
        .filter_map(|pid| Some((u32::try_from(pid).ok()?, program(pid)?)))
        .collect()
}

fn program(pid: libc::c_int) -> Option<PathBuf> {
    let mut buffer = [0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let size = u32::try_from(buffer.len()).ok()?;
    // SAFETY: the kernel writes at most `size` bytes into `buffer`.
    let length = unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), size) };
    let length = usize::try_from(length).ok().filter(|&length| length > 0)?;
    let path = std::str::from_utf8(buffer.get(..length)?).ok()?;
    Some(PathBuf::from(path))
}

/// Until the result is dropped, the Mac does not fall asleep by itself, and macOS does not slow this
/// program down because its window is hidden (App Nap). Closing the lid still works.
///
/// `reason` can be read by everybody on this Mac, for example with `pmset -g assertions`.
pub fn stay_awake(reason: &str) -> Box<dyn Any> {
    let options = NSActivityOptions::UserInitiated;
    let reason = NSString::from_str(reason);
    // The activity ends when its last owner is gone. Without a pool of its own, the thread would
    // stay one until it ends.
    autoreleasepool(|_| {
        Box::new(NSProcessInfo::processInfo().beginActivityWithOptions_reason(options, &reason))
    })
}

/// How hot the Mac is, from 0 (cool) to 3 (critical). `None` for a step that is not known yet
pub fn heat() -> Option<u8> {
    // As in `stay_awake`, for threads without a pool of their own
    let state = autoreleasepool(|_| NSProcessInfo::processInfo().thermalState());
    let steps = [
        ThermalState::Nominal,
        ThermalState::Fair,
        ThermalState::Serious,
        ThermalState::Critical,
    ];
    (0..)
        .zip(steps)
        .find(|(_, step)| *step == state)
        .map(|(at, _)| at)
}

pub fn is_low_power_mode() -> bool {
    autoreleasepool(|_| NSProcessInfo::processInfo().isLowPowerModeEnabled())
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    #[test]
    fn the_mac_may_sleep_again_afterwards() {
        let reason = format!("test {}", std::process::id());
        let is_kept_awake = || {
            let output = Command::new("/usr/bin/pmset")
                .args(["-g", "assertions"])
                .output();
            let text = String::from_utf8(output.unwrap().stdout).unwrap();
            text.lines()
                .any(|line| line.contains("PreventUserIdleSystemSleep") && line.contains(&reason))
        };
        for _ in 0..2 {
            assert!(!is_kept_awake());
            let awake = stay_awake(&reason);
            assert!(is_kept_awake());
            drop(awake);
        }
        assert!(!is_kept_awake());
    }

    #[test]
    fn this_mac_has_a_temperature() {
        assert!(heat().is_some());
        let output = Command::new("/usr/bin/pmset").arg("-g").output().unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        let line = text.lines().find(|line| line.contains("lowpowermode"));
        // A Mac without a battery may not have this setting.
        if let Some(line) = line {
            assert_eq!(is_low_power_mode(), line.trim().ends_with('1'));
        }
    }

    #[test]
    fn numbers_can_have_32_and_64_bits() {
        assert_eq!(parse_number(&78_i32.to_ne_bytes()), Some(78));
        let ram = 25_769_803_776_i64;
        assert_eq!(parse_number(&ram.to_ne_bytes()), Some(25_769_803_776));
        // A name that this macOS does not have, a negative number, and a text
        assert_eq!(parse_number(&[]), None);
        assert_eq!(parse_number(&(-1_i32).to_ne_bytes()), None);
        assert_eq!(parse_number(b"25G"), None);
    }

    /// 2026-12-24: `total = 3072.00M  used = 1529.50M  free = 1542.50M  (encrypted)`
    fn recorded(total: u64, available: u64, used: u64) -> Vec<u8> {
        let mut bytes = Vec::new();
        for number in [total, available, used] {
            bytes.extend(number.to_ne_bytes());
        }
        bytes.extend(16_384_u32.to_ne_bytes());
        bytes.extend(1_u32.to_ne_bytes());
        bytes
    }

    #[test]
    fn swap_is_only_believed_if_it_adds_up() {
        let mib = |half: u64| half * (1 << 19);
        let bytes = recorded(mib(6144), mib(3085), mib(3059));
        assert_eq!(parse_swap(&bytes), Some((3_221_225_472, 1_603_796_992)));
        assert_eq!(parse_swap(&recorded(0, 0, 0)), Some((0, 0)));

        assert_eq!(parse_swap(&recorded(10, 9, 8)), None);
        assert_eq!(parse_swap(&recorded(1, u64::MAX, 2)), None);
        assert_eq!(parse_swap(&bytes[..24]), None);
        assert_eq!(parse_swap(&[]), None);
        assert_eq!(parse_swap(b"total = 3072,00M  used = 1529,50M"), None);
    }

    #[test]
    fn this_mac_answers() {
        let ram = number(c"hw.memsize").unwrap().unwrap();
        assert!(ram >= 8 << 30);
        assert_eq!(number(c"llm.manager.unknown").unwrap(), None);
        assert!(swap().unwrap().is_some());

        let size = number(c"hw.pagesize").unwrap().unwrap();
        let pages = pages().unwrap();
        let all = pages.free - pages.speculative
            + pages.files
            + pages.programs
            + pages.wired
            + pages.compressor;
        // The rest belongs to the firmware and is not counted.
        assert!(all * size <= ram, "{pages:?}");
        assert!(all * size > ram / 10 * 8, "{pages:?}");
    }

    #[test]
    fn processes_have_a_size_and_a_path() {
        let own = process(std::process::id()).unwrap();
        assert!(own.footprint > 100_000 && own.resident > 100_000, "{own:?}");
        assert_eq!(process(u32::MAX), None);
        assert_eq!(process(i32::MAX as u32), None);

        let path = std::env::current_exe().unwrap();
        let path = path.canonicalize().unwrap();
        let found = programs()
            .into_iter()
            .find(|(pid, _)| *pid == std::process::id());
        assert_eq!(found.unwrap().1.canonicalize().unwrap(), path);
    }
}
