//! What else happened on this Mac during a test.
//!
//! Heat, swap or another request can cost half of the speed. Nothing of that is corrected here. The
//! result says it, so that nobody compares two numbers that cannot be compared.

use std::fmt;
use std::process::{Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::load::{Load, Meter, Work};
use crate::mac;
use crate::system::{MUCH_SWAP, Memory, Sample};

/// How much more swap says that the memory was not enough for the test. The next round number above
/// what is known to be harmless, because macOS also moves away what nobody uses. Measured in December
/// 2026 on a Mac with 24 GB:
///
/// - Qwen3-VL-8B, 0.8 GB more (2.1 to 2.9 GB): as fast as the day before, within 3 %
/// - Gemma 4 26B, 3.6 GB more (5.2 to 8.8 GB): nobody knows, because other programs were busy too
/// - Qwen3.8 27B with about 10 GB of swap, in August: 3.1 in place of 7.85 tokens per second
///
/// Nothing is known between 0.8 and 3.6 GB, and nothing about models of 20 GB, which push other
/// programs out in any case. How much there is altogether counts too, see [`MUCH_SWAP`].
const MORE_SWAP: u64 = 1_000_000_000;

/// Two cores that work all the time, in percent of one core. Not measured with a model, but chosen
/// so that it says something: this Mac with an IDE and two browsers that nobody uses is at 70 to 150
/// (December 2026), and a warning in every result would warn of nothing. A build, a backup or a
/// video conference is above it.
const MUCH_LOAD: u32 = 200;

/// Where the power comes from
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Power {
    pub is_battery: bool,
    /// In percent. `None` for a Mac without a battery
    pub charge: Option<u8>,
}

impl Power {
    /// Starts `pmset`, which takes some milliseconds.
    fn read() -> Option<Self> {
        let output = Command::new("/usr/bin/pmset")
            .args(["-g", "batt"])
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        Self::parse(&String::from_utf8_lossy(&output.ok()?.stdout))
    }

    /// `Now drawing from 'AC Power'`, and with a battery a line with `-InternalBattery-0` and `57%;`
    fn parse(text: &str) -> Option<Self> {
        let source = text.lines().next()?.split('\'').nth(1)?;
        let is_battery = match source {
            "AC Power" => false,
            "Battery Power" => true,
            _ => return None,
        };
        let battery = text.lines().find(|line| line.contains("InternalBattery"));
        let charge = battery.and_then(|line| {
            let (before, _) = line.split_once('%')?;
            before.split_whitespace().last()?.parse().ok()
        });
        Some(Self { is_battery, charge })
    }
}

/// How hot macOS says that this Mac is
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Heat {
    Normal,
    /// Warm. Models are already somewhat slower.
    Fair,
    /// Much slower
    Serious,
    Critical,
}

impl Heat {
    fn read() -> Option<Self> {
        match mac::heat()? {
            0 => Some(Self::Normal),
            1 => Some(Self::Fair),
            2 => Some(Self::Serious),
            _ => Some(Self::Critical),
        }
    }

    /// More than what a long text does to a cool Mac without a fan
    fn is_unusual(self) -> bool {
        self >= Self::Serious
    }
}

/// What is around the model at one moment, besides the memory. `None` is unknown, never a guess.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Around {
    pub power: Option<Power>,
    pub is_low_power_mode: Option<bool>,
    pub heat: Option<Heat>,
    /// The app downloads something, which needs the SSD and the processor.
    pub is_downloading: Option<bool>,
}

/// Below this, a battery may not last for many tests.
const LOW_CHARGE: u8 = 30;

/// What speaks against many tests right now. Only a hint, because it can change at any time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerHint {
    /// In percent, and the power supply is not connected
    LowBattery(u8),
    LowPowerMode,
}

impl Around {
    pub fn power_hints(&self) -> Vec<PowerHint> {
        let charge = self.power.filter(|power| power.is_battery);
        let charge = charge.and_then(|power| power.charge);
        let battery = charge.filter(|charge| *charge < LOW_CHARGE);
        let is_slow = self.is_low_power_mode == Some(true);
        let hints = [
            battery.map(PowerHint::LowBattery),
            is_slow.then_some(PowerHint::LowPowerMode),
        ];
        hints.into_iter().flatten().collect()
    }
}

/// Where [`Around`] and [`Work`] come from. A test of the code has its own values, like for
/// [`Memory`].
#[derive(Clone)]
pub struct Surroundings {
    around: Arc<dyn Fn() -> Around + Send + Sync>,
    work: Arc<dyn Fn() -> Work + Send + Sync>,
}

impl Surroundings {
    /// Only the owner of the downloads knows whether one is running. The function is called every
    /// few seconds on another thread.
    pub fn of_this_mac(is_downloading: impl Fn() -> Option<bool> + Send + Sync + 'static) -> Self {
        let meter = Mutex::new(Meter::new());
        let around = move || Around {
            power: Power::read(),
            is_low_power_mode: Some(mac::is_low_power_mode()),
            heat: Heat::read(),
            is_downloading: is_downloading(),
        };
        Self::new(around).with_work(move || {
            let mut meter = meter.lock().unwrap_or_else(PoisonError::into_inner);
            meter.read()
        })
    }

    /// Without [`Self::with_work`], nobody knows what other programs do.
    pub fn new(look: impl Fn() -> Around + Send + Sync + 'static) -> Self {
        Self {
            around: Arc::new(look),
            work: Arc::new(Work::default),
        }
    }

    pub fn with_work(self, look: impl Fn() -> Work + Send + Sync + 'static) -> Self {
        Self {
            work: Arc::new(look),
            ..self
        }
    }

    pub fn look(&self) -> Around {
        (self.around)()
    }

    pub(super) fn work(&self) -> Work {
        (self.work)()
    }
}

impl fmt::Debug for Surroundings {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("Surroundings")
    }
}

/// The state of this Mac before or after a test. Sizes are in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Moment {
    pub power: Option<Power>,
    pub is_low_power_mode: Option<bool>,
    pub heat: Option<Heat>,
    /// As macOS itself counts it, see [`crate::system`]
    pub free_percent: Option<u64>,
    /// What another program could still get without making the Mac slow
    pub available: Option<u64>,
    pub swap: Option<u64>,
    /// Of the program that runs the model. Without the weights for llama-server
    pub server_memory: Option<u64>,
}

impl Moment {
    fn new(sample: Sample, around: Around, server_memory: Option<u64>) -> Self {
        Self {
            power: around.power,
            is_low_power_mode: around.is_low_power_mode,
            heat: around.heat,
            free_percent: sample.free_percent,
            available: sample.usage.map(|usage| usage.available()),
            swap: sample.swap.map(|swap| swap.used),
            server_memory,
        }
    }
}

/// The whole time of a test. Every new field needs to be one that an old result can be without.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Conditions {
    pub before: Moment,
    pub after: Moment,
    pub most_swap: Option<u64>,
    pub hottest: Option<Heat>,
    /// The Mac had not cooled down before a question about the speed.
    pub started_warm: Option<bool>,
    /// At any time during the test, like all of the following ones
    pub was_on_battery: Option<bool>,
    pub was_low_power_mode: Option<bool>,
    pub was_downloading: Option<bool>,
    /// Another program has used the model. LM Studio does not say it.
    pub had_other_request: Option<bool>,
    /// What other programs did with the processor, in the question about the speed during which they
    /// did the most. The questions with tools do not count, because nobody measures their speed.
    pub others: Option<Load>,
}

/// Something that makes a result hard to compare with others
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Doubt {
    /// The memory was not enough.
    MoreSwap {
        before: u64,
        most: u64,
    },
    /// It did not grow, but there was a lot of it from the beginning.
    MuchSwap(u64),
    Heat(Heat),
    Battery,
    LowPowerMode,
    OtherRequest,
    Download,
    /// Other programs kept the processor busy.
    Load(Load),
}

impl Conditions {
    /// Not stored, so that old results profit from better rules.
    pub fn doubts(&self) -> Vec<Doubt> {
        let swap = self.before.swap.zip(self.most_swap);
        let swap = swap.and_then(|(before, most)| {
            if most.saturating_sub(before) >= MORE_SWAP {
                Some(Doubt::MoreSwap { before, most })
            } else {
                (most >= MUCH_SWAP).then_some(Doubt::MuchSwap(most))
            }
        });
        let was = |state: Option<bool>, doubt| (state == Some(true)).then_some(doubt);
        [
            swap,
            self.hottest
                .filter(|heat| heat.is_unusual() || self.started_warm == Some(true))
                .map(Doubt::Heat),
            was(self.was_on_battery, Doubt::Battery),
            was(self.was_low_power_mode, Doubt::LowPowerMode),
            was(self.had_other_request, Doubt::OtherRequest),
            was(self.was_downloading, Doubt::Download),
            self.others
                .clone()
                .filter(|load| load.percent >= MUCH_LOAD)
                .map(Doubt::Load),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    fn add(&mut self, sample: Sample, around: Around) {
        let or = |known: &mut Option<bool>, new: Option<bool>| {
            // "Yes" stays, and "unknown" does not become "no".
            *known = match (*known, new) {
                (Some(true), _) | (_, Some(true)) => Some(true),
                (known, new) => known.or(new),
            };
        };
        self.most_swap = self.most_swap.max(sample.swap.map(|swap| swap.used));
        self.hottest = self.hottest.max(around.heat);
        or(
            &mut self.was_on_battery,
            around.power.map(|power| power.is_battery),
        );
        or(&mut self.was_low_power_mode, around.is_low_power_mode);
        or(&mut self.was_downloading, around.is_downloading);
    }
}

/// Does the work and looks at this Mac before, after and all the time in between, on a thread of its
/// own so that it does not delay a measurement.
pub(super) fn watch<T>(
    memory: &Memory,
    surroundings: &Surroundings,
    every: Duration,
    server_memory: impl Fn() -> Option<u64>,
    work: impl FnOnce() -> T,
) -> (T, Conditions) {
    let look = || (memory.sample(), surroundings.look());
    let (sample, around) = look();
    let mut conditions = Conditions {
        before: Moment::new(sample, around, server_memory()),
        ..Conditions::default()
    };
    conditions.add(sample, around);

    let (running, ended) = channel::<()>();
    let result = thread::scope(|scope| {
        let (look, conditions) = (&look, &mut conditions);
        scope.spawn(move || {
            // Ends as soon as the work does, because nothing is ever sent.
            while ended.recv_timeout(every) == Err(RecvTimeoutError::Timeout) {
                let (sample, around) = look();
                conditions.add(sample, around);
            }
        });
        let _running = running;
        work()
    });

    let (sample, around) = look();
    conditions.add(sample, around);
    conditions.after = Moment::new(sample, around, server_memory());
    (result, conditions)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::super::load::Busiest;
    use super::*;
    use crate::system::Swap;

    const GB: u64 = 1_000_000_000;

    #[test]
    fn a_low_battery_is_only_worth_a_hint() {
        let hints = |is_battery, charge, is_low_power_mode| {
            let around = Around {
                power: Some(Power { is_battery, charge }),
                is_low_power_mode: Some(is_low_power_mode),
                ..Around::default()
            };
            around.power_hints()
        };
        assert_eq!(hints(true, Some(30), false), []);
        assert_eq!(hints(true, Some(29), false), [PowerHint::LowBattery(29)]);
        assert_eq!(hints(false, Some(5), false), []);
        assert_eq!(hints(true, None, true), [PowerHint::LowPowerMode]);
        assert_eq!(hints(true, Some(8), true).len(), 2);
        assert_eq!(Around::default().power_hints(), []);
    }

    #[test]
    fn power_as_pmset_writes_it() {
        let parse = |text: &str| Power::parse(text);
        let power = |is_battery, charge| Some(Power { is_battery, charge });
        let battery = "Now drawing from 'Battery Power'\n \
                       -InternalBattery-0 (id=1234567)\t57%; discharging; 4:02 remaining present: true\n";
        assert_eq!(parse(battery), power(true, Some(57)));
        let full = "Now drawing from 'AC Power'\n \
                    -InternalBattery-0 (id=1234567)\t100%; charged; 0:00 remaining present: true\n";
        assert_eq!(parse(full), power(false, Some(100)));
        assert_eq!(parse("Now drawing from 'AC Power'\n"), power(false, None));
        for unknown in ["", "Now drawing from 'UPS Power'\n", "No batteries"] {
            assert_eq!(parse(unknown), None);
        }
    }

    #[test]
    fn this_mac_answers() {
        let around = Surroundings::of_this_mac(|| Some(true)).look();
        assert!(
            around.power.is_some() && around.heat.is_some(),
            "{around:?}"
        );
        assert_eq!(around.is_downloading, Some(true));
        let work = Surroundings::of_this_mac(|| None).work();
        assert!(work.all.is_some() && !work.processes.is_empty());
    }

    fn quiet() -> Around {
        Around {
            power: Some(Power {
                is_battery: false,
                charge: Some(80),
            }),
            is_low_power_mode: Some(false),
            heat: Some(Heat::Normal),
            is_downloading: Some(false),
        }
    }

    fn with_swap(used: u64) -> Sample {
        Sample {
            swap: Some(Swap {
                used,
                total: 8 * GB,
            }),
            ..Sample::default()
        }
    }

    /// The conditions if this is what a test sees one after the other
    fn seen(states: Vec<(Sample, Around)>) -> Conditions {
        let left = states.len();
        let state = Arc::new(Mutex::new((states, 0)));
        let (one, other) = (state.clone(), state.clone());
        let at = |state: &(Vec<(Sample, Around)>, usize)| state.1.min(state.0.len() - 1);
        let memory = Memory::new(move || {
            let state = one.lock().unwrap();
            state.0[at(&state)].0
        });
        let surroundings = Surroundings::new(move || {
            let mut state = other.lock().unwrap();
            let around = state.0[at(&state)].1;
            state.1 += 1;
            around
        });
        let work = || {
            while state.lock().unwrap().1 + 1 < left {
                thread::sleep(Duration::from_millis(1));
            }
            "done"
        };
        let every = Duration::from_millis(1);
        let (result, conditions) = watch(&memory, &surroundings, every, || Some(5), work);
        assert_eq!(result, "done");
        conditions
    }

    #[test]
    fn nothing_happens_in_a_quiet_test() {
        let conditions = seen(vec![(with_swap(GB), quiet()); 4]);
        assert_eq!(conditions.doubts(), []);
        assert_eq!(conditions.before, conditions.after);
        assert_eq!(conditions.before.swap, Some(GB));
        assert_eq!(conditions.before.server_memory, Some(5));
        assert_eq!(conditions.was_on_battery, Some(false));
        // A little more swap is normal.
        let little = seen(vec![
            (with_swap(3 * GB), quiet()),
            (with_swap(3 * GB + 200_000_000), quiet()),
        ]);
        assert_eq!(little.doubts(), []);
        // It does not grow, but a lot of it slows down the test all the same.
        let much = seen(vec![(with_swap(10 * GB), quiet()); 2]);
        assert_eq!(much.doubts(), [Doubt::MuchSwap(10 * GB)]);
    }

    /// The numbers of the first four real results, all of December 26, 2026
    #[test]
    fn swap_that_changed_nothing_is_no_doubt() {
        let doubts = |before: u64, most: u64, percent| {
            let load = Load {
                percent,
                busiest: None,
            };
            let conditions = Conditions {
                before: Moment {
                    swap: Some(before * GB / 100),
                    ..Moment::default()
                },
                most_swap: Some(most * GB / 100),
                others: Some(load),
                ..Conditions::default()
            };
            let doubts = conditions.doubts().into_iter();
            let names = doubts.map(|doubt| match doubt {
                Doubt::MoreSwap { .. } => "more swap",
                Doubt::Load(_) => "load",
                _ => "something else",
            });
            names.collect::<Vec<_>>()
        };
        assert_eq!(doubts(214, 214, 100), [""; 0], "Qwen3.5-9B");
        assert_eq!(doubts(211, 289, 100), [""; 0], "Qwen3-VL-8B");
        assert_eq!(doubts(292, 292, 100), [""; 0], "gpt-oss-20b");
        assert_eq!(doubts(523, 884, 223), ["more swap", "load"], "Gemma 4 26B");
    }

    #[test]
    fn everything_in_between_counts() {
        let changed = |change: fn(&mut Around)| {
            let mut around = quiet();
            change(&mut around);
            // Only for a moment in the middle: before and after, nothing is to be seen.
            let states = vec![
                (with_swap(GB), quiet()),
                (with_swap(GB), around),
                (with_swap(GB), quiet()),
            ];
            seen(states).doubts()
        };
        let battery = changed(|around| {
            around.power = Some(Power {
                is_battery: true,
                charge: Some(79),
            });
        });
        assert_eq!(battery, [Doubt::Battery]);
        let low = changed(|around| around.is_low_power_mode = Some(true));
        assert_eq!(low, [Doubt::LowPowerMode]);
        let download = changed(|around| around.is_downloading = Some(true));
        assert_eq!(download, [Doubt::Download]);
        let hot = changed(|around| around.heat = Some(Heat::Serious));
        assert_eq!(hot, [Doubt::Heat(Heat::Serious)]);
        assert_eq!(changed(|around| around.heat = Some(Heat::Fair)), []);

        let swap = seen(vec![
            (with_swap(GB), quiet()),
            (with_swap(3 * GB), quiet()),
            (with_swap(2 * GB), quiet()),
        ]);
        let more = Doubt::MoreSwap {
            before: GB,
            most: 3 * GB,
        };
        assert_eq!(swap.doubts(), [more]);
        assert_eq!(swap.after.swap, Some(2 * GB));

        let other = Conditions {
            had_other_request: Some(true),
            ..Conditions::default()
        };
        assert_eq!(other.doubts(), [Doubt::OtherRequest]);
    }

    #[test]
    fn a_normal_day_of_other_programs_is_no_doubt() {
        let doubts = |percent| {
            let load = Load {
                percent,
                busiest: Some(Busiest {
                    name: "compiler".to_owned(),
                    percent: percent / 2,
                }),
            };
            let conditions = Conditions {
                others: Some(load.clone()),
                ..Conditions::default()
            };
            (conditions.doubts(), load)
        };
        assert_eq!(doubts(150).0, []);
        let (much, load) = doubts(740);
        assert_eq!(much, [Doubt::Load(load)]);
    }

    #[test]
    fn unknown_is_not_no() {
        let conditions = seen(vec![(Sample::default(), Around::default()); 3]);
        assert_eq!(conditions, {
            let moment = Moment {
                server_memory: Some(5),
                ..Moment::default()
            };
            Conditions {
                before: moment,
                after: moment,
                ..Conditions::default()
            }
        });
        assert_eq!(conditions.doubts(), []);
    }
}
