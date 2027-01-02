//! The memory of this Mac right now, and whether a model has room in it at this moment.
//!
//! This is a different question than the [verdict](crate::memory::Verdict): that one compares a
//! model with what the GPU may use at all, and does not change while other apps come and go.
//!
//! # Which number says what
//!
//! - **Free in percent** (`kern.memorystatus_level`, also in `memory_pressure`): everything that is
//!   neither wired nor compressed. The memory of open apps counts as **free** here, because macOS
//!   could compress it. So 78 % can be free although apps use half of the memory. Good for seeing
//!   how much is left while a model runs, not for deciding whether another one has room.
//! - **Counters of the kernel** (`vm_stat`): the same definition as Activity Monitor. They tell
//!   apart what can be thrown away (files) and what has to be compressed or swapped (apps), so
//!   [`Usage::available`] is calculated from them.
//! - **Memory of a process**: for llama-server without the weights, which are a mapped file.
//!   macOS counts what the GPU holds of them as wired, but not for this process.

use std::fmt;
use std::io;
use std::path::Path;
use std::sync::Arc;

use crate::mac;
pub use crate::mac::ProcessMemory;
use crate::memory::{Estimate, MemoryLimit};

/// As long as not more than this is missing, nobody is asked: macOS swaps it out, and that works.
///
/// It lies between two cases that were measured with Qwen3.6 and 64K context. When it was loaded
/// on 2026-12-23, the swap grew by 1.5 GB, and it ran as usual. On 2026-12-24, with an IDE and two
/// browsers open, 6.5 GB were missing before the start.
const TOLERATED: u64 = 3_000_000_000;

/// What is wired without any model. Measured: 2.6 to 3.5 GB. Everything above is taken for the
/// memory of loaded models, so a smaller number here would promise too much.
const WIRED_BY_MACOS: u64 = 3_500_000_000;

/// Swap that is more than the usual leftover. After normal use of the default model, it was 2.3 GB.
pub(crate) const MUCH_SWAP: u64 = 4_000_000_000;

/// What the large models need, if the Mac has at least this much memory.
const RECOMMENDED_LIMIT: u64 = 20_480 << 20;
const RAM_FOR_RECOMMENDED_LIMIT: u64 = 24 << 30;
/// Only shown. The app never changes a setting of the system.
pub const RAISE_LIMIT: &str = "sudo sysctl iogpu.wired_limit_mb=20480";

/// How hard macOS has to work for free memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pressure {
    Normal,
    /// Compresses and swaps
    High,
    /// The next step is to end apps.
    Critical,
}

impl Pressure {
    /// `kern.memorystatus_vm_pressure_level`. Another number is not guessed at.
    fn new(level: u64) -> Option<Self> {
        match level {
            1 => Some(Self::Normal),
            2 => Some(Self::High),
            4 => Some(Self::Critical),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swap {
    pub used: u64,
    pub total: u64,
}

/// What the memory is used for, in bytes
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    pub free: u64,
    /// Contents of files, and what apps have marked as not needed
    pub cached: u64,
    /// Not compressed
    pub apps: u64,
    /// macOS itself and what the GPU holds
    pub wired: u64,
    pub compressed: u64,
}

impl Usage {
    fn new(pages: mac::Pages, page_size: u64) -> Self {
        let bytes = |pages: u64| pages.saturating_mul(page_size);
        let purgeable = pages.purgeable.min(pages.programs);
        Self {
            // What was read ahead is in both, and belongs to the files.
            free: bytes(pages.free.saturating_sub(pages.speculative)),
            cached: bytes(pages.files.saturating_add(purgeable)),
            apps: bytes(pages.programs - purgeable),
            wired: bytes(pages.wired),
            compressed: bytes(pages.compressor),
        }
    }

    /// "Memory Used" in Activity Monitor
    pub fn used(self) -> u64 {
        self.apps + self.wired + self.compressed
    }

    /// What a model can get without making the Mac slow: everything that is not used, and half of
    /// the memory of apps. macOS compresses that to less than half (measured: 2.15 to 1).
    pub fn available(self) -> u64 {
        self.free + self.cached + self.apps / 2
    }
}

/// The memory at one moment. Everything that macOS does not say is `None`, never a guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Sample {
    pub ram: Option<u64>,
    /// As macOS itself counts it, see the top of this module
    pub free_percent: Option<u64>,
    pub pressure: Option<Pressure>,
    pub swap: Option<Swap>,
    pub usage: Option<Usage>,
}

impl Sample {
    /// Takes some microseconds.
    pub fn read() -> Self {
        let number = |name| mac::number(name).ok().flatten();
        let page_size = number(c"hw.pagesize");
        Self {
            ram: number(c"hw.memsize"),
            free_percent: number(c"kern.memorystatus_level").filter(|&percent| percent <= 100),
            pressure: number(c"kern.memorystatus_vm_pressure_level").and_then(Pressure::new),
            swap: mac::swap()
                .ok()
                .flatten()
                .map(|(total, used)| Swap { used, total }),
            usage: mac::pages()
                .zip(page_size)
                .map(|(pages, size)| Usage::new(pages, size)),
        }
    }

    /// Whether a model has room right now. `leaving` is what the start itself ends.
    pub fn room_for(&self, need: Estimate, leaving: Leaving) -> Room {
        let Some(usage) = self.usage else {
            return Room::Unknown;
        };
        let available = usage.available().saturating_add(leaving.bytes(usage));
        let missing = |need: u64| need.saturating_sub(available);
        match need.high() {
            _ if missing(need.low()) > TOLERATED => Room::Short(Shortage {
                missing: to_half_gb(missing(need.low())),
                apps: to_half_gb(usage.apps),
            }),
            Some(high) if missing(high) <= TOLERATED => Room::Enough,
            _ => Room::Unknown,
        }
    }

    /// Swap that is left over from before slows everything down that comes back from it.
    pub fn much_swap(&self) -> Option<u64> {
        let used = self.swap?.used;
        (used >= MUCH_SWAP).then_some(used)
    }
}

/// An estimate must not look like a measurement.
fn to_half_gb(bytes: u64) -> u64 {
    const HALF: u64 = 500_000_000;
    bytes.saturating_add(HALF / 2) / HALF * HALF
}

/// What the GPU should be able to use, if it may use less than the large models of a Mac of this size
/// need. A limit that somebody has set is gone after a restart, unless a LaunchDaemon sets it again.
pub fn better_limit(limit: MemoryLimit, ram: Option<u64>) -> Option<u64> {
    let has_enough_ram = ram.is_some_and(|ram| ram >= RAM_FOR_RECOMMENDED_LIMIT);
    (has_enough_ram && limit.bytes < RECOMMENDED_LIMIT).then_some(RECOMMENDED_LIMIT)
}

/// Whether a model has room right now
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Room {
    Enough,
    Short(Shortage),
    /// Too little is known about the model or the memory, or only the upper bound does not fit.
    Unknown,
}

/// Both are rounded to half a GB, so they do not change with every sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortage {
    pub missing: u64,
    /// What other apps use at the moment
    pub apps: u64,
}

/// Models that a start ends before it loads the new one. Only what the app really ends may be in
/// here: a model in Ollama stays, so its memory does not come back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Leaving {
    /// llama-server, Splash or both: all that is wired and belongs to nobody else
    pub server: bool,
    /// Size of the models that are unloaded in LM Studio
    pub lm_studio: u64,
    /// Size of the models that stay, whoever has loaded them
    pub staying: u64,
}

impl Leaving {
    /// How much more is available when they are gone.
    ///
    /// The estimate of a model would count too much: if it has not been used for some minutes,
    /// the GPU lets go of the weights, and then they are among the files that count as available
    /// already. So this looks at what is wired now.
    fn bytes(self, usage: Usage) -> u64 {
        let held = usage.wired.saturating_sub(WIRED_BY_MACOS);
        let held = held.saturating_sub(self.staying);
        let wired_by_lm_studio = held.min(self.lm_studio);
        // MLX has the weights in normal memory, and one half of that counts as available already.
        let rest_of_lm_studio = (self.lm_studio - wired_by_lm_studio).min(usage.apps) / 2;
        let by_server = if self.server {
            held - wired_by_lm_studio
        } else {
            0
        };
        wired_by_lm_studio + rest_of_lm_studio + by_server
    }
}

/// Where the samples come from. A test has its own ones, so it does not depend on the apps that are
/// open on this Mac.
#[derive(Clone)]
pub struct Memory(Arc<dyn Fn() -> Sample + Send + Sync>);

impl Memory {
    pub fn of_this_mac() -> Self {
        Self::new(Sample::read)
    }

    pub fn new(read: impl Fn() -> Sample + Send + Sync + 'static) -> Self {
        Self(Arc::new(read))
    }

    pub fn sample(&self) -> Sample {
        (self.0)()
    }
}

impl fmt::Debug for Memory {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("Memory")
    }
}

/// `None` if there is no such process, or if it belongs to somebody else.
pub fn process_memory(pid: u32) -> Option<ProcessMemory> {
    mac::process(pid)
}

/// Whether the program is a part of LM Studio, also of the one without a window.
pub(crate) fn is_lm_studio(path: &Path) -> bool {
    path.iter()
        .any(|part| part == "LM Studio.app" || part == ".lmstudio")
}

/// The processes of LM Studio, the largest first. It loads a model in one of them, but does not say
/// in which.
pub fn lm_studio_processes() -> Vec<(u32, ProcessMemory)> {
    let mut found: Vec<_> = mac::programs()
        .into_iter()
        .filter(|(_, path)| is_lm_studio(path))
        .filter_map(|(pid, _)| Some((pid, mac::process(pid)?)))
        .collect();
    found.sort_by_key(|(_, memory)| std::cmp::Reverse(memory.footprint));
    found
}

/// The two numbers that [`MemoryLimit`] is made of: the memory of this Mac, and the limit in MB.
pub(crate) fn limits() -> io::Result<(Option<u64>, Option<u64>)> {
    Ok((
        mac::number(c"hw.memsize")?,
        mac::number(c"iogpu.wired_limit_mb")?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1_000_000_000;
    /// 24 GB as the vendor counts them
    const RAM: u64 = 24 << 30;

    /// This Mac on 2026-12-24 with an IDE, two browsers and several smaller apps, and no model.
    /// `memory_pressure` said 78 % free at the same time.
    const BUSY: mac::Pages = mac::Pages {
        free: 16_873 + 1_975,
        speculative: 1_975,
        files: 410_403,
        programs: 772_337,
        purgeable: 33_075,
        wired: 199_674,
        compressor: 121_203,
    };

    /// What the four numbers leave is free. Of its 24 GiB (25.8 GB), macOS counts 24.9 GB.
    fn usage(cached: u64, apps: u64, wired: u64, compressed: u64) -> Usage {
        Usage {
            free: gb(249) - cached - apps - wired - compressed,
            cached,
            apps,
            wired,
            compressed,
        }
    }

    fn sample(usage: Usage) -> Sample {
        Sample {
            usage: Some(usage),
            ..Sample::default()
        }
    }

    fn gb(tenths: u64) -> u64 {
        tenths * GB / 10
    }

    fn missing(room: Room) -> u64 {
        match room {
            Room::Short(shortage) => shortage.missing,
            other => panic!("{other:?}"),
        }
    }

    const QWEN3_5: Estimate = Estimate::about(8_274_527_904);
    const QWEN3_6: Estimate = Estimate::about(19_959_212_561);
    const QWEN4: Estimate = Estimate::about(19_417_889_480);

    #[test]
    fn counts_like_activity_monitor() {
        let usage = Usage::new(BUSY, 16_384);
        assert_eq!(usage.free, 16_873 * 16_384);
        assert_eq!(usage.apps, (772_337 - 33_075) * 16_384);
        assert_eq!(usage.used(), 1_060_139 * 16_384);
        assert_eq!(usage.available(), 13_598_425_088);
        // Everything is counted once.
        let all = usage.free + usage.cached + usage.used();
        assert_eq!(
            all,
            (16_873 + 410_403 + 772_337 + 199_674 + 121_203) * 16_384
        );

        // More than everything is not possible.
        let odd = mac::Pages {
            speculative: 9_999_999,
            purgeable: 9_999_999,
            ..BUSY
        };
        let odd = Usage::new(odd, 16_384);
        assert_eq!((odd.free, odd.apps), (0, 0));
    }

    #[test]
    fn a_large_model_is_short_of_memory_next_to_an_ide_and_a_browser() {
        let busy = sample(Usage::new(BUSY, 16_384));
        let none = Leaving::default();
        assert_eq!(missing(busy.room_for(QWEN3_6, none)), gb(65));
        assert_eq!(missing(busy.room_for(QWEN4, none)), gb(60));
        assert_eq!(busy.room_for(QWEN3_5, none), Room::Enough);
    }

    #[test]
    fn a_large_model_has_room_when_big_apps_are_closed() {
        // Up to 6 GB in small apps, and something compressed from before
        let none = Leaving::default();
        for quiet in [
            usage(4 * GB, 4 * GB, gb(33), 0),
            usage(6 * GB, 6 * GB, gb(34), gb(15)),
        ] {
            assert_eq!(
                sample(quiet).room_for(QWEN3_6, none),
                Room::Enough,
                "{quiet:?}"
            );
            assert_eq!(sample(quiet).room_for(QWEN4, none), Room::Enough);
        }
    }

    #[test]
    fn unknown_is_not_enough() {
        let none = Leaving::default();
        let room = |need| sample(usage(0, 4 * GB, gb(35), 0)).room_for(need, none);
        assert_eq!(Sample::default().room_for(QWEN3_5, none), Room::Unknown);
        assert_eq!(room(Estimate::UNKNOWN), Room::Unknown);
        // 19.4 GB available
        assert_eq!(room(Estimate::at_most(22 * GB)), Room::Enough);
        assert_eq!(room(Estimate::at_most(23 * GB)), Room::Unknown);
        assert_eq!(room(Estimate::at_least(10 * GB)), Room::Unknown);
        assert_eq!(missing(room(Estimate::at_least(23 * GB))), gb(35));
        let part = Estimate::about(23 * GB) + Estimate::at_most(9 * GB);
        assert_eq!(missing(room(part)), gb(35));
    }

    #[test]
    fn a_model_that_leaves_gives_its_memory_back() {
        // Qwen3.6 is loaded and in use: about 5 % free
        let loaded = usage(gb(5), gb(5), gb(223), gb(4));
        let switch = Leaving {
            server: true,
            ..Leaving::default()
        };
        assert_eq!(sample(loaded).room_for(QWEN4, switch), Room::Enough);
        assert!(missing(sample(loaded).room_for(QWEN4, Leaving::default())) > 17 * GB);

        // Not used for a while: the weights are among the files and must not count twice.
        let idle = usage(18 * GB, GB, gb(35), GB);
        assert_eq!(switch.bytes(idle), 0);

        // Ollama has 10 GB of what is wired, and keeps them.
        let staying = Leaving {
            staying: 10 * GB,
            ..switch
        };
        assert_eq!(staying.bytes(loaded), gb(88));
        assert_eq!(
            Leaving {
                staying: GB,
                ..Leaving::default()
            }
            .bytes(loaded),
            0
        );
    }

    #[test]
    fn a_model_in_lm_studio_may_be_wired_or_not() {
        let leaving = Leaving {
            lm_studio: 12 * GB,
            ..Leaving::default()
        };
        assert_eq!(leaving.bytes(usage(0, 6 * GB, gb(155), 0)), 12 * GB);
        // One half of it is available without unloading it.
        assert_eq!(leaving.bytes(usage(0, 18 * GB, gb(35), 0)), 6 * GB);
        assert_eq!(leaving.bytes(usage(0, 12 * GB, gb(75), 0)), 8 * GB);
        // Never more than there is
        assert_eq!(leaving.bytes(usage(0, 2 * GB, gb(35), 0)), GB);
        // Both at the same time
        let both = Leaving {
            server: true,
            ..leaving
        };
        assert_eq!(both.bytes(usage(0, 2 * GB, gb(205), 0)), 17 * GB);
    }

    #[test]
    fn warns_of_much_swap_and_a_low_limit() {
        let swapped = |used| Sample {
            swap: Some(Swap {
                used,
                total: 8 * GB,
            }),
            ..Sample::default()
        };
        assert_eq!(swapped(gb(23)).much_swap(), None);
        assert_eq!(swapped(gb(41)).much_swap(), Some(gb(41)));
        assert_eq!(Sample::default().much_swap(), None);

        let low = |mb, ram| better_limit(MemoryLimit::new(mb, RAM), ram) == Some(21_474_836_480);
        assert!(!low(20_480, Some(RAM)) && !low(22_000, Some(RAM)));
        // 0 is the default of macOS: two thirds
        assert!(low(0, Some(RAM)) && low(18_000, Some(RAM)));
        // A Mac with 16 GB cannot have it, and nobody knows what an unknown one can have.
        assert!(!low(0, Some(16 << 30)) && !low(0, None));
    }

    #[test]
    fn only_known_levels_are_a_pressure() {
        let levels = [0, 1, 2, 3, 4, 5].map(Pressure::new);
        let (normal, high) = (Some(Pressure::Normal), Some(Pressure::High));
        assert_eq!(
            levels,
            [None, normal, high, None, Some(Pressure::Critical), None]
        );
        assert!(Pressure::Critical > Pressure::High && Pressure::High > Pressure::Normal);
    }

    #[test]
    fn this_mac_answers() {
        let sample = Memory::of_this_mac().sample();
        assert!(sample.ram.is_some_and(|ram| ram >= 8 << 30), "{sample:?}");
        assert!(sample.free_percent.is_some() && sample.pressure.is_some());
        let swap = sample.swap.unwrap();
        assert!(swap.used <= swap.total);
        let usage = sample.usage.unwrap();
        assert!(
            usage.used() < sample.ram.unwrap() && usage.wired > GB,
            "{usage:?}"
        );
        // Cannot fail, whether LM Studio runs or not.
        assert!(lm_studio_processes().iter().all(|(pid, _)| *pid > 0));
    }
}
