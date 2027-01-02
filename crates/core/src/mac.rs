//! Questions to macOS about its memory, its processor, its heat, its open apps and its login items,
//! requests not to fall asleep and to quit an app, and the way into the Trash.
//!
//! The only place with `unsafe` code of its own. The window asks every two seconds, and starting
//! `sysctl` and `vm_stat` each time would cost about a thousand times more than these calls. The
//! questions only read, need no special rights, and are answered in binary form, so there is no text
//! whose decimal point could be a comma.
#![allow(unsafe_code)]

use std::any::Any;
use std::ffi::{CStr, c_void};
use std::io;
use std::mem::{self, MaybeUninit};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::LazyLock;
use std::time::Duration;

use objc2::msg_send;
use objc2::rc::autoreleasepool;
use objc2::runtime::AnyClass;
#[cfg(not(test))]
use objc2_app_kit::NSRunningApplication;
use objc2_app_kit::{NSApplicationActivationPolicy, NSWorkspace};
use objc2_foundation::{
    NSActivityOptions, NSFileManager, NSProcessInfo, NSProcessInfoThermalState as ThermalState,
    NSString, NSURL,
};

use crate::hugging_face::Date;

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

/// The day at this time, in seconds since 1970, in the time zone of this Mac
pub fn local_date(seconds: u64) -> Option<Date> {
    let parts = local_parts(seconds)?;
    Some(Date {
        year: u16::try_from(parts.tm_year + 1900).ok()?,
        month: u8::try_from(parts.tm_mon + 1).ok()?,
        day: u8::try_from(parts.tm_mday).ok()?,
    })
}

/// What the clock of this Mac showed at this time, as hour and minute
pub fn local_time(seconds: u64) -> Option<(u8, u8)> {
    let parts = local_parts(seconds)?;
    Some((
        u8::try_from(parts.tm_hour).ok()?,
        u8::try_from(parts.tm_min).ok()?,
    ))
}

fn local_parts(seconds: u64) -> Option<libc::tm> {
    let time = libc::time_t::try_from(seconds).ok()?;
    let mut parts = MaybeUninit::<libc::tm>::zeroed();
    // SAFETY: Both pointers are valid during the call. It writes `parts` as a whole, or returns null.
    unsafe {
        if libc::localtime_r(&raw const time, parts.as_mut_ptr()).is_null() {
            return None;
        }
        Some(parts.assume_init())
    }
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

fn host() -> libc::mach_port_t {
    // Every question for the port gives the process one more right to it, so it is asked once.
    static HOST: LazyLock<libc::mach_port_t> = LazyLock::new(|| {
        #[allow(deprecated, reason = "one call is no reason for another crate")]
        // SAFETY: has no arguments and cannot fail.
        unsafe {
            libc::mach_host_self()
        }
    });
    *HOST
}

/// The same counters as in `vm_stat`
pub fn pages() -> Option<Pages> {
    let mut counters = MaybeUninit::<libc::vm_statistics64>::zeroed();
    let mut count = libc::HOST_VM_INFO64_COUNT;
    // SAFETY: `count` is the size of `counters` in the unit that the kernel expects, and it
    // writes at most that much.
    let result = unsafe {
        libc::host_statistics64(
            host(),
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

/// How long all cores together have worked, in steps of 10 ms: for programs, for the ones with a low
/// priority, and for macOS itself. Every counter starts again at zero after 2^32 steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ticks([u32; 3]);

impl Ticks {
    pub fn since(self, before: Self) -> Duration {
        let steps = self.0.into_iter().zip(before.0);
        let steps = steps.map(|(now, before)| u64::from(now.wrapping_sub(before)));
        Duration::from_millis(steps.sum::<u64>() * 10)
    }
}

/// Everything that runs on this Mac, also what belongs to others, and the kernel
pub fn ticks() -> Option<Ticks> {
    let mut load = libc::host_cpu_load_info { cpu_ticks: [0; 4] };
    let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
    // SAFETY: `count` is the size of `load` in the unit that the kernel expects, and it writes at
    // most that much.
    let result = unsafe {
        libc::host_statistics64(
            host(),
            libc::HOST_CPU_LOAD_INFO,
            (&raw mut load).cast(),
            &raw mut count,
        )
    };
    let states = [
        libc::CPU_STATE_USER,
        libc::CPU_STATE_NICE,
        libc::CPU_STATE_SYSTEM,
    ];
    (result == libc::KERN_SUCCESS)
        .then(|| Ticks(states.map(|state| load.cpu_ticks[state as usize])))
}

/// How long a process has worked since its start
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessorTime {
    pub used: Duration,
    /// When the process has started, in a unit of the kernel. Tells it from a later one with the
    /// same number.
    pub started: u64,
}

/// `None` if there is no such process, or if it belongs to somebody else.
#[allow(deprecated, reason = "one call is no reason for another crate")]
pub fn processor_time(pid: u32) -> Option<ProcessorTime> {
    // How many nanoseconds the unit of the kernel has, as a fraction
    static UNIT: LazyLock<(u128, u128)> = LazyLock::new(|| {
        let mut unit = libc::mach_timebase_info { numer: 0, denom: 0 };
        // SAFETY: the kernel only writes the two numbers.
        let result = unsafe { libc::mach_timebase_info(&raw mut unit) };
        match unit.denom {
            1.. if result == libc::KERN_SUCCESS => (unit.numer.into(), unit.denom.into()),
            _ => (1, 1),
        }
    });
    let info = usage(pid)?;
    let used = u128::from(info.ri_user_time) + u128::from(info.ri_system_time);
    let (numer, denom) = *UNIT;
    let nanoseconds = u64::try_from(used * numer / denom).ok()?;
    Some(ProcessorTime {
        used: Duration::from_nanos(nanoseconds),
        started: info.ri_proc_start_abstime,
    })
}

/// `None` if there is no such process, or if it belongs to somebody else.
pub fn process(pid: u32) -> Option<ProcessMemory> {
    usage(pid).map(|info| ProcessMemory {
        footprint: info.ri_phys_footprint,
        resident: info.ri_resident_size,
    })
}

fn usage(pid: u32) -> Option<libc::rusage_info_v4> {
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
    Some(unsafe { info.assume_init() })
}

/// All processes with their programs. Processes of others have no path.
pub fn programs() -> Vec<(u32, PathBuf)> {
    let pids = pids().into_iter();
    pids.filter_map(|pid| Some((pid, program(pid)?))).collect()
}

pub fn pids() -> Vec<u32> {
    // SAFETY: without a buffer, the call only says how many processes there are.
    let count = unsafe { libc::proc_listallpids(ptr::null_mut(), 0) };
    // Some more, because new ones can start in between.
    let mut pids = vec![0_i32; usize::try_from(count).unwrap_or(0) + 64];
    let bytes = libc::c_int::try_from(mem::size_of_val(&pids[..])).unwrap_or(0);
    // SAFETY: the kernel writes at most `bytes` bytes into `pids`.
    let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    pids.truncate(usize::try_from(count).unwrap_or(0));
    pids.into_iter()
        .filter_map(|pid| u32::try_from(pid).ok())
        .collect()
}

pub fn program(pid: u32) -> Option<PathBuf> {
    let pid = libc::c_int::try_from(pid).ok()?;
    let mut buffer = [0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let size = u32::try_from(buffer.len()).ok()?;
    // SAFETY: the kernel writes at most `size` bytes into `buffer`.
    let length = unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), size) };
    let length = usize::try_from(length).ok().filter(|&length| length > 0)?;
    let path = std::str::from_utf8(buffer.get(..length)?).ok()?;
    Some(PathBuf::from(path))
}

/// The process that has started this one, also if it belongs to somebody else: between a terminal and
/// its shell is a `login` of root. 1 (launchd) if that one has ended.
pub fn parent(pid: u32) -> Option<u32> {
    let pid = libc::c_int::try_from(pid).ok()?;
    let mut info = MaybeUninit::<libc::proc_bsdshortinfo>::zeroed();
    let size = libc::c_int::try_from(size_of::<libc::proc_bsdshortinfo>()).ok()?;
    // SAFETY: the kernel writes at most `size` bytes into `info`.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDT_SHORTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written != size {
        return None;
    }
    // SAFETY: only has numbers, for which zeros are valid.
    Some(unsafe { info.assume_init() }.pbsi_ppid)
}

/// The process for which this one works, as Activity Monitor groups them. Parts of Safari are started
/// by launchd, and nothing else tells that they belong to it. `None` if macOS does not say it: the
/// function is in no header, so a later version may not have it any more.
pub fn responsible(pid: u32) -> Option<u32> {
    type Ask = unsafe extern "C" fn(libc::pid_t) -> libc::pid_t;
    static ASK: LazyLock<Option<Ask>> = LazyLock::new(|| {
        let name = c"responsibility_get_pid_responsible_for_pid";
        // SAFETY: `name` ends with a zero.
        let found = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
        // SAFETY: takes and returns the number of a process, like every version since macOS 10.14.
        (!found.is_null()).then(|| unsafe { mem::transmute::<*mut c_void, Ask>(found) })
    });
    let ask = (*ASK)?;
    // SAFETY: it only gets a number, and one without a process is no problem.
    let found = unsafe { ask(libc::pid_t::try_from(pid).ok()?) };
    u32::try_from(found).ok().filter(|&found| found > 0)
}

/// A program that macOS knows as an app, also one without any window
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenApp {
    pub pid: u32,
    /// `None` for a program without a bundle
    pub bundle: Option<PathBuf>,
    /// Such as `com.apple.Safari`
    pub id: Option<String>,
    /// In the language of the user
    pub name: Option<String>,
    /// The others are only in the menu bar, or cannot be seen at all.
    pub is_in_dock: bool,
}

pub fn open_apps() -> Vec<OpenApp> {
    // As in `stay_awake`, for threads without a pool of their own. macOS allows this from any thread.
    autoreleasepool(|_| {
        let apps = NSWorkspace::sharedWorkspace().runningApplications();
        let apps = apps.iter().filter_map(|app| {
            let bundle = app.bundleURL().and_then(|url| url.path());
            Some(OpenApp {
                pid: u32::try_from(app.processIdentifier()).ok()?,
                bundle: bundle.map(|path| PathBuf::from(path.to_string())),
                id: app.bundleIdentifier().map(|id| id.to_string()),
                name: app.localizedName().map(|name| name.to_string()),
                is_in_dock: app.activationPolicy() == NSApplicationActivationPolicy::Regular,
            })
        });
        apps.collect()
    })
}

/// The same as "Quit" in the menu of the app: it may ask whether to save something, and then it stays
/// open. `false` if macOS could not pass it on.
pub fn ask_to_quit(pid: u32) -> bool {
    // These are the real apps of whoever runs the tests.
    #[cfg(test)]
    panic!("a test must not quit process {pid}");
    #[cfg(not(test))]
    autoreleasepool(|_| {
        let pid = libc::pid_t::try_from(pid).ok();
        let app = pid.and_then(NSRunningApplication::runningApplicationWithProcessIdentifier);
        app.is_some_and(|app| app.terminate())
    })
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

/// Moves a file or a whole folder into the Trash of its disk, like the Finder. Says where it is now:
/// if the name is taken there, macOS adds the time to it.
pub fn move_to_trash(path: &Path) -> io::Result<PathBuf> {
    // This is the real Trash of whoever runs the tests.
    #[cfg(test)]
    {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        assert!(name.starts_with("llm-manager-trial-"), "{name}");
    }
    let text = path.to_str().ok_or(io::ErrorKind::InvalidInput)?;
    // As in `stay_awake`, for threads without a pool of their own
    autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(text));
        let mut place = None;
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url, Some(&mut place))
            .map_err(|error| io::Error::other(error.localizedDescription().to_string()))?;
        let place = place.and_then(|url| url.path());
        // It is in the Trash, but nobody can move it back from here.
        let place = place.ok_or_else(|| io::Error::other("macOS does not say where it is now"))?;
        Ok(PathBuf::from(place.to_string()))
    })
}

// Only so that the class below is there. All of it goes through its messages.
#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

/// Whether the user has switched off this LaunchAgent in System Settings. Everybody may ask that, and
/// the answer takes one or two milliseconds. `false` if macOS does not know it.
pub fn is_agent_switched_off(plist: &Path) -> bool {
    /// `SMAppServiceStatusRequiresApproval`. The others are: 0 not registered, 1 enabled, 3 not found
    const REQUIRES_APPROVAL: isize = 2;

    // Since macOS 13
    let (Some(class), Some(plist)) = (AnyClass::get(c"SMAppService"), plist.to_str()) else {
        return false;
    };
    // As in `stay_awake`, for threads without a pool of their own
    autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(plist));
        // SAFETY: the class method takes an `NSURL` and returns an `NSInteger`, as its header says.
        let status: isize = unsafe { msg_send![class, statusForLegacyURL: &*url] };
        status == REQUIRES_APPROVAL
    })
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::time::Instant;

    use super::*;

    #[test]
    fn dates_are_those_of_the_calendar() {
        // Noon in London, so it is the same day almost everywhere.
        let date = local_date(1_766_664_000).unwrap();
        assert_eq!((date.year, date.month, date.day), (2025, 12, 25));
        assert_eq!(local_date(u64::MAX), None);
        // Some time zones are off by half an hour.
        let minute = |seconds: u64| local_time(1_766_664_000 + seconds).unwrap().1;
        assert_eq!(minute(300), (minute(0) + 5) % 60);
        assert_eq!(local_time(u64::MAX), None);
    }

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
    fn an_unknown_agent_is_not_switched_off() {
        // Else the question would always be answered with "no".
        let class = AnyClass::get(c"SMAppService").unwrap();
        assert!(
            class
                .class_method(objc2::sel!(statusForLegacyURL:))
                .is_some()
        );
        let folder = tempfile::tempdir().unwrap();
        assert!(!is_agent_switched_off(&folder.path().join("a.plist")));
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

    /// Together with a time that they are not older than. macOS counts all cores anew only a few times
    /// per second for all programs together, and else answers with numbers that are up to a second old.
    fn new_ticks() -> (Instant, Ticks) {
        let mut asked = Instant::now();
        let old = ticks().unwrap();
        loop {
            let now = Instant::now();
            let new = ticks().unwrap();
            if new.since(old) > Duration::ZERO {
                return (asked, new);
            }
            asked = now;
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn work_is_seen_in_the_time_of_the_process_and_of_all_cores() {
        let own = std::process::id();
        // Around everything else: on a busy Mac, a lot of time can pass between two lines.
        let (start, first) = new_ticks();
        let before = processor_time(own).unwrap();
        // Other tests may work at the same time, so there is no upper limit.
        let work = Duration::from_millis(200);
        let used = || {
            let after = processor_time(own).unwrap();
            assert_eq!(after.started, before.started);
            after.used - before.used
        };
        while used() < work {}
        // From after the work
        let all = new_ticks().1.since(first);
        let used = used();
        assert!(all >= work / 2, "{all:?}");
        // The unit is right: one core cannot work for longer than the time that has passed. The
        // counters of all cores go up in steps.
        let cores = std::thread::available_parallelism().unwrap().get() as u32;
        let most = start.elapsed() * cores;
        assert!(used <= most, "{used:?} of {most:?}");
        let step = Duration::from_millis(100) * cores;
        assert!(all <= most + step, "{all:?} of {most:?}");

        assert_eq!(processor_time(u32::MAX), None);
        assert!(pids().contains(&own));
    }

    #[test]
    fn counters_of_the_processor_start_again_at_zero() {
        let before = Ticks([u32::MAX - 1, 10, 7]);
        let after = Ticks([3, 15, 7]);
        assert_eq!(after.since(before), Duration::from_millis(100));
        assert_eq!(after.since(after), Duration::ZERO);
    }

    #[test]
    fn processes_have_parents() {
        let own = std::process::id();
        assert_eq!(parent(own), Some(std::os::unix::process::parent_id()));
        let mut child = Command::new("/bin/sleep").arg("10").spawn().unwrap();
        let (pid, found) = (child.id(), parent(child.id()));
        // Works for this one or for whoever has started it, but not for nobody.
        let works_for = responsible(pid);
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(found, Some(own));
        assert!(works_for.is_some());

        // launchd belongs to root.
        assert_eq!(parent(1), Some(0));
        assert_eq!(parent(u32::MAX), None);
        assert_eq!(parent(i32::MAX as u32), None);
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
