//! The results of all tests, one line of JSON for each, in `test-results.jsonl`.
//!
//! A new result is only ever added at the end, so nothing that goes wrong can harm the ones before.
//! A line that cannot be read, because it is damaged or from a newer version of the app, stays where
//! it is and is only counted.
//!
//! Every write waits for the disk, so call it in `spawn_blocking`.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::RangeInclusive;
use std::thread;
use std::time::{Duration, Instant};

use crate::atomic_file;
use crate::control::{Lock, lock_file};
use crate::model::Model;
use crate::paths::Paths;
use crate::trial::{Program, QUESTIONS, Report};

/// A second copy of the app only needs a moment for a line.
const LOCK_TIMEOUT: Duration = Duration::from_secs(5);
/// So many of the last tests say how long the next one takes.
const USUAL_OF: usize = 5;
/// So many minutes the first test of a model took, from the fastest to one that thinks before each
/// step (December 2026).
const FIRST_TEST: RangeInclusive<u64> = 5..=17;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Results {
    /// The oldest first
    pub reports: Vec<Report>,
    /// Number of lines that cannot be read
    pub unreadable: usize,
}

impl Results {
    /// Without the file, there are no results yet.
    pub fn load(paths: &Paths) -> io::Result<Self> {
        let content = match fs::read(paths.test_results()) {
            Ok(content) => content,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        let mut results = Self::default();
        for line in lines(&content) {
            match read(line) {
                Line::Empty => {}
                Line::Result(report) => results.reports.push(*report),
                Line::Unreadable => results.unreadable += 1,
            }
        }
        Ok(results)
    }

    /// All results of this model, the newest first
    pub fn of(&self, model: &Model) -> impl Iterator<Item = &Report> {
        let reports = self.reports.iter().rev();
        reports.filter(|report| report.subject.is(model))
    }

    /// How long a test of this model takes in this program, in seconds. The one in the middle of the
    /// last tests, because a single one may have waited for a cool Mac. Without a test in this program,
    /// those in another one say more than nothing.
    pub fn usual_seconds(&self, model: &Model, program: Program) -> Option<f64> {
        let same = || {
            self.of(model)
                .filter(|report| report.questions == QUESTIONS)
        };
        let has_own = same().any(|report| report.subject.program == program);
        let same = same().filter(|report| !has_own || report.subject.program == program);
        let mut seconds: Vec<f64> = same.map(|report| report.seconds).take(USUAL_OF).collect();
        seconds.sort_by(f64::total_cmp);
        seconds.get(seconds.len() / 2).copied()
    }

    /// How many minutes the tests of all these models take, one after the other. Both ends are the same
    /// if each of them was tested before.
    pub fn usual_minutes<'a>(
        &self,
        models: impl IntoIterator<Item = (&'a Model, Program)>,
    ) -> RangeInclusive<u64> {
        let (mut known, mut first_tests) = (0.0, 0);
        for (model, program) in models {
            match self.usual_seconds(model, program) {
                Some(seconds) => known += seconds,
                None => first_tests += 1,
            }
        }
        let known = known / 60.0;
        let with = |minutes: &u64| {
            let all = known + (first_tests * minutes) as f64;
            (all.round() as u64).max(1)
        };
        with(FIRST_TEST.start())..=with(FIRST_TEST.end())
    }
}

enum Line {
    Empty,
    Result(Box<Report>),
    Unreadable,
}

/// With their ends, so nothing is lost if they are written again
fn lines(content: &[u8]) -> impl Iterator<Item = &[u8]> {
    content.split_inclusive(|byte| *byte == b'\n')
}

fn read(line: &[u8]) -> Line {
    if line.trim_ascii().is_empty() {
        return Line::Empty;
    }
    serde_json::from_slice(line).map_or(Line::Unreadable, Line::Result)
}

/// Adds one line. If the last one was cut off, for example by a power failure, the new one does not
/// become a part of it.
pub fn add(paths: &Paths, report: &Report) -> io::Result<()> {
    let _lock = lock(paths)?;
    let mut file = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(paths.test_results())?;
    let length = file.seek(SeekFrom::End(0))?;
    let mut line = Vec::new();
    if length > 0 {
        let mut last = [0];
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;
        if last != *b"\n" {
            line.push(b'\n');
        }
    }
    serde_json::to_writer(&mut line, report)?;
    line.push(b'\n');
    // One write, so the line is there as a whole or not at all if the app ends in between.
    let written = file.write_all(&line).and_then(|()| file.sync_all());
    if written.is_err() {
        // On a full disk, one half of the line may be there.
        let _ = file.set_len(length);
    }
    written
}

/// Removes one result. `false` if it was not there any more. This is the only thing that writes the
/// file again, and every other line stays as it is, also those that cannot be read.
pub fn remove(paths: &Paths, report: &Report) -> io::Result<bool> {
    let _lock = lock(paths)?;
    let content = match fs::read(paths.test_results()) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let stays = |line: &&[u8]| match read(line) {
        Line::Result(other) => !is_same(&other, report),
        Line::Empty | Line::Unreadable => true,
    };
    let left: Vec<&[u8]> = lines(&content).filter(stays).collect();
    let left = left.concat();
    if left.len() == content.len() {
        return Ok(false);
    }
    atomic_file::write(&paths.test_results(), &left)?;
    Ok(true)
}

/// Two tests never run at once, so the time of the start is enough. The model is only there in case
/// somebody has changed the clock.
fn is_same(one: &Report, other: &Report) -> bool {
    one.started_at == other.started_at && one.subject == other.subject
}

/// Also for a second copy of the app. A line that is added while another copy replaces the file would
/// be lost.
fn lock(paths: &Paths) -> io::Result<Lock> {
    let start = Instant::now();
    loop {
        if let Some(lock) = lock_file(&paths.test_results_lock())? {
            return Ok(lock);
        }
        if start.elapsed() >= LOCK_TIMEOUT {
            let message = "a second copy of the app does not let go of the results";
            return Err(io::Error::other(message));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde_json::json;

    use super::*;
    use crate::model::{Format, ModelFile, Source, Status};

    fn model() -> Model {
        let file = ModelFile {
            path: PathBuf::from("/models/small.gguf"),
            size_bytes: 5,
            also_used_by: Vec::new(),
        };
        Model {
            id: "lmstudio:maker/small".to_owned(),
            name: "Small".to_owned(),
            source: Source::LmStudio,
            format: Format::Gguf,
            files: vec![file],
            helpers: Vec::new(),
            shared: Vec::new(),
            size_bytes: 5,
            quantization: Some("Q4_K_M".to_owned()),
            architecture: None,
            max_context: None,
            status: Status::Ready,
            lms_key: None,
            gguf: None,
            mlx: None,
        }
    }

    fn report(started_at: u64) -> Report {
        let report = json!({
            "questions": QUESTIONS, "started_at": started_at, "seconds": 300.123,
            "subject": {
                "key": "small", "name": "Small", "program": "llama_server", "format": "gguf",
                "file": "/models/small.gguf", "size_bytes": 5, "quantization": "Q4_K_M",
                "context": 65536,
            },
            "short_text": { "first_token_seconds": 4.5, "answer_tokens": 256 },
            "long_text": { "state": "left_out", "context": 8192, "needed": 24000 },
            "cases": [{ "case": "two_calls", "outcome": "wrong", "answer": "Zwei\nZeilen „ü“" }],
        });
        serde_json::from_value(report).unwrap()
    }

    struct Folder {
        _root: tempfile::TempDir,
        paths: Paths,
    }

    impl Folder {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let paths = Paths::under(root.path());
            Self { _root: root, paths }
        }

        fn load(&self) -> Results {
            Results::load(&self.paths).unwrap()
        }

        fn starts(&self) -> Vec<u64> {
            let reports = self.load().reports.into_iter();
            reports.map(|report| report.started_at).collect()
        }

        fn content(&self) -> Vec<u8> {
            fs::read(self.paths.test_results()).unwrap()
        }

        fn write(&self, content: &[u8]) {
            fs::create_dir_all(&self.paths.app_support).unwrap();
            fs::write(self.paths.test_results(), content).unwrap();
        }
    }

    #[test]
    fn every_result_is_one_line_at_the_end() {
        let folder = Folder::new();
        assert_eq!(folder.load(), Results::default());
        add(&folder.paths, &report(1)).unwrap();
        let first = folder.content();
        add(&folder.paths, &report(2)).unwrap();
        let both = folder.content();
        assert!(both.starts_with(&first));
        assert_eq!(both.iter().filter(|byte| **byte == b'\n').count(), 2);
        let results = folder.load();
        assert_eq!(results.reports, [report(1), report(2)]);
        assert_eq!(results.unreadable, 0);
    }

    #[test]
    fn damaged_lines_stay_and_block_nothing() {
        let folder = Folder::new();
        let good = serde_json::to_string(&report(1)).unwrap();
        // Not JSON, not text, JSON of something else, a question that only a newer version knows
        let newer = good.replace("two_calls", "a_new_question");
        let mut content = format!("{good}\nhalf a li\n").into_bytes();
        content.extend(b"\xff\xfe\0\n\n");
        content.extend(format!("{{\"a\": 1}}\n{newer}\n").bytes());
        folder.write(&content);
        let results = folder.load();
        assert_eq!((results.reports, results.unreadable), (vec![report(1)], 4));

        add(&folder.paths, &report(2)).unwrap();
        assert!(folder.content().starts_with(&content));
        assert_eq!(folder.starts(), [1, 2]);

        // Only the one line is gone, and everything else has stayed byte for byte.
        assert!(remove(&folder.paths, &report(1)).unwrap());
        let rest = content[good.len() + 1..].to_vec();
        assert!(folder.content().starts_with(&rest));
        let results = folder.load();
        assert_eq!((results.reports, results.unreadable), (vec![report(2)], 4));
        assert!(!remove(&folder.paths, &report(1)).unwrap());
    }

    #[test]
    fn a_line_that_was_cut_off_does_not_harm_the_next_one() {
        let line = serde_json::to_string(&report(1)).unwrap() + "\n";
        for length in [1, line.len() / 2, line.len() - 2] {
            let folder = Folder::new();
            folder.write(&line.as_bytes()[..length]);
            add(&folder.paths, &report(2)).unwrap();
            let results = folder.load();
            assert_eq!((results.reports, results.unreadable), (vec![report(2)], 1));
        }
        // Only the end of the line is missing, so the result is there.
        let folder = Folder::new();
        folder.write(line.trim_end().as_bytes());
        assert_eq!(folder.starts(), [1]);
        add(&folder.paths, &report(2)).unwrap();
        assert_eq!(folder.starts(), [1, 2]);
        assert!(remove(&folder.paths, &report(2)).unwrap());
        assert_eq!(folder.content(), line.as_bytes());
    }

    #[test]
    fn two_copies_of_the_app_do_not_disturb_each_other() {
        let folder = Folder::new();
        for number in 0..5 {
            add(&folder.paths, &report(number)).unwrap();
        }
        thread::scope(|scope| {
            for copy in 1..=4 {
                let paths = &folder.paths;
                scope.spawn(move || {
                    for number in 0..5 {
                        add(paths, &report(copy * 100 + number)).unwrap();
                    }
                });
            }
            // This replaces the file, while the others add to it.
            for number in 0..5 {
                assert!(remove(&folder.paths, &report(number)).unwrap());
            }
        });
        let mut starts = folder.starts();
        starts.sort_unstable();
        let expected = (1..=4).flat_map(|copy| (0..5).map(move |number| copy * 100 + number));
        assert_eq!(starts, expected.collect::<Vec<u64>>());
        assert_eq!(folder.load().unreadable, 0);
    }

    #[test]
    fn a_failure_changes_nothing_and_is_reported() {
        let folder = Folder::new();
        add(&folder.paths, &report(1)).unwrap();
        add(&folder.paths, &report(2)).unwrap();
        let before = folder.content();
        atomic_file::tests::full_disk_for(Some("test-results.jsonl"));
        let removed = remove(&folder.paths, &report(1));
        atomic_file::tests::full_disk_for(None);
        assert_eq!(removed.unwrap_err().kind(), io::ErrorKind::StorageFull);
        assert_eq!(folder.content(), before);

        // A folder in the place of the file
        let folder = Folder::new();
        fs::create_dir_all(folder.paths.test_results()).unwrap();
        assert!(Results::load(&folder.paths).is_err());
        assert!(add(&folder.paths, &report(1)).is_err());
        assert!(remove(&folder.paths, &report(1)).is_err());
    }

    #[test]
    fn a_result_belongs_to_the_file_and_not_to_the_key() {
        let mut renamed = report(2);
        renamed.subject.key = "other".to_owned();
        renamed.subject.context = 8192;
        let mut replaced = report(3);
        replaced.subject.size_bytes = 6;
        let mut elsewhere = report(4);
        elsewhere.subject.file = "/models/other.gguf".into();
        let mut requantized = report(5);
        requantized.subject.quantization = None;
        let results = Results {
            reports: vec![report(1), renamed, replaced, elsewhere, requantized],
            unreadable: 0,
        };
        let starts = |model: &Model| -> Vec<u64> {
            results.of(model).map(|report| report.started_at).collect()
        };
        let mut model = model();
        assert_eq!(starts(&model), [2, 1]);
        // A projector next to it that was added later is not a part of the model.
        model.size_bytes = 9;
        assert_eq!(starts(&model), [2, 1]);
        model.files[0].path = "/models/other.gguf".into();
        assert_eq!(starts(&model), [4]);
    }

    #[test]
    fn the_usual_time_is_not_the_one_of_a_single_test() {
        let model = model();
        let with = |seconds: &[f64]| Results {
            reports: seconds
                .iter()
                .map(|&seconds| Report {
                    seconds,
                    ..report(1)
                })
                .collect(),
            unreadable: 0,
        };
        let usual = |results: &Results| results.usual_seconds(&model, Program::LlamaServer);
        assert_eq!(usual(&with(&[])), None);
        assert_eq!(usual(&with(&[300.0])), Some(300.0));
        assert_eq!(usual(&with(&[300.0, 900.0, 310.0])), Some(310.0));
        // Long ago, with another version of the server
        let changed = with(&[900.0, 900.0, 900.0, 300.0, 300.0, 310.0, 320.0, 330.0]);
        assert_eq!(usual(&changed), Some(310.0));
        let mut other = with(&[300.0]);
        other.reports[0].questions = QUESTIONS + 1;
        assert_eq!(usual(&other), None);

        // Splash is three times as fast with the same file. Before its first test, nobody knows that.
        let mut both = with(&[300.0, 310.0, 320.0]);
        let in_splash = |results: &Results| results.usual_seconds(&model, Program::Splash);
        assert_eq!(in_splash(&both), Some(310.0));
        both.reports[0].subject.program = Program::Splash;
        both.reports[0].seconds = 110.0;
        assert_eq!((in_splash(&both), usual(&both)), (Some(110.0), Some(320.0)));
    }

    #[test]
    fn the_time_of_several_tests_says_how_sure_it_is() {
        let known = model();
        let mut new = model();
        new.quantization = None;
        let results = Results {
            reports: vec![report(1)],
            unreadable: 0,
        };
        let minutes = |models: &[&Model]| {
            let models = models.iter().map(|&model| (model, Program::LlamaServer));
            results.usual_minutes(models)
        };
        assert_eq!(minutes(&[&known]), 5..=5);
        assert_eq!(minutes(&[&known, &known]), 10..=10);
        assert_eq!(minutes(&[&new, &known, &new]), 15..=39);
    }
}
