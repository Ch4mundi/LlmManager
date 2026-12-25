//! Against a server on this Mac that behaves as badly as the internet. No test needs the network,
//! the real model folder or a real wait.

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::ops::Range;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, MutexGuard};

use super::check::tests::checksum;
use super::*;
use crate::fake_hugging_face::{FakeHuggingFace, Reply};
use crate::hugging_face::{Link, Pieces, RemoteFile, Timing};

mod queue;

const SHA: &str = "a483e9e6cbd595906af30beda3187c2663a1118c";
const BLOCK: u64 = 10_000;
const FREE: u64 = 100_000_000_000;

/// What the server does instead of the right answer
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// Ends the connection after so many bytes.
    Cut(usize),
    /// Sends nothing more after so many bytes.
    Silent(usize),
    Status(u16),
    /// Ignores the range.
    WholeFile,
    /// The right length from another place
    OtherRange,
    /// Says that the file has another size.
    OtherSize,
    ShorterPiece,
    LongerPiece,
}

struct World {
    files: BTreeMap<String, Vec<u8>>,
    /// The last link that has worked
    used: usize,
    /// Links up to this one have expired.
    expired: usize,
    /// For the next requests for content, one after the other
    faults: VecDeque<Fault>,
    /// For all of them
    always: Option<Fault>,
    /// Instead of leading to the content
    start: Option<Reply>,
    pace: Option<(usize, Duration)>,
    /// Path and range of every right answer
    sent: Vec<(String, Range<u64>)>,
    /// How many new links were given out
    links: usize,
}

/// Hugging Face, with the same files in every repository
struct Hub {
    server: FakeHuggingFace,
    world: Arc<Mutex<World>>,
}

impl Hub {
    fn new(files: &[(&str, usize)]) -> Self {
        let content = |(path, size): &(&str, usize)| ((*path).to_owned(), noise(path, *size));
        let world = Arc::new(Mutex::new(World {
            files: files.iter().map(content).collect(),
            used: 0,
            expired: 0,
            faults: VecDeque::new(),
            always: None,
            start: None,
            pace: None,
            sent: Vec::new(),
            links: 0,
        }));
        let shared = Arc::clone(&world);
        let answer = move |request: &str| shared.lock().unwrap().answer(request);
        Self {
            server: FakeHuggingFace::with_headers(answer),
            world,
        }
    }

    fn world(&self) -> MutexGuard<'_, World> {
        self.world.lock().unwrap()
    }

    fn content(&self, path: &str) -> Vec<u8> {
        self.world().files[path].clone()
    }

    fn order(&self, format: Format) -> Order {
        self.order_of("Model", format)
    }

    /// As the list of files says it. Files with more than one block count as large.
    fn order_of(&self, name: &str, format: Format) -> Order {
        let world = self.world();
        let files = world.files.iter().map(|(path, content)| RemoteFile {
            path: path.clone(),
            size_bytes: content.len() as u64,
            checksum: Some(checksum(content, content.len() as u64 > BLOCK)),
        });
        Order {
            repo: RepoId::parse(&format!("maker/{name}")).unwrap(),
            sha: SHA.to_owned(),
            format,
            version: Version {
                name: "Model-Q8_0".to_owned(),
                quantization: Some("Q8_0".to_owned()),
                files: files.collect(),
            },
        }
    }

    /// How many bytes were sent, also in unfinished pieces that the server knows about
    fn sent_bytes(&self) -> u64 {
        let world = self.world();
        world
            .sent
            .iter()
            .map(|(_, range)| range.end - range.start)
            .sum()
    }
}

/// Always the same for the same name, and nowhere the same as somewhere else
fn noise(name: &str, size: usize) -> Vec<u8> {
    let add = |seed: u64, byte| seed.wrapping_mul(31).wrapping_add(u64::from(byte));
    let seed = name.bytes().fold(1, add);
    let mut random = fastrand::Rng::with_seed(seed);
    (0..size).map(|_| random.u8(..)).collect()
}

impl World {
    fn answer(&mut self, request: &str) -> Reply {
        let path = request.split(' ').nth(1).unwrap();
        if let Some((_, path)) = path.split_once(&format!("/resolve/{SHA}/")) {
            if let Some(reply) = &self.start {
                return reply.clone();
            }
            self.links += 1;
            return Reply::redirect(format!("/cdn/{}/{path}", self.links));
        }
        let (link, path) = path.strip_prefix("/cdn/").unwrap().split_once('/').unwrap();
        let link: usize = link.parse().unwrap();
        if link <= self.expired {
            return Reply::status(403);
        }
        self.used = self.used.max(link);
        let range = request
            .lines()
            .find_map(|line| line.strip_prefix("range: bytes="));
        let (first, last) = range.unwrap().split_once('-').unwrap();
        let range = first.parse::<usize>().unwrap()..last.parse::<usize>().unwrap() + 1;
        self.piece(path, range)
    }

    fn piece(&mut self, path: &str, range: Range<usize>) -> Reply {
        let Some(content) = self.files.get(path) else {
            return Reply::status(404);
        };
        let size = content.len();
        if range.end > size {
            return Reply::status(416);
        }
        let mut body = content[range.clone()].to_vec();
        let answer = |body: Vec<u8>, range: &Range<usize>, size: usize| Reply {
            status: 206,
            ..Reply::ok(body).with(
                "Content-Range",
                format!("bytes {}-{}/{size}", range.start, range.end - 1),
            )
        };
        let whole = Reply {
            pace: self.pace,
            ..answer(body.clone(), &range, size)
        };
        let length = Some(body.len() as u64);
        match self.faults.pop_front().or(self.always) {
            None => {
                let sent = range.start as u64..range.end as u64;
                self.sent.push((path.to_owned(), sent));
                whole
            }
            Some(Fault::Cut(bytes)) => {
                body.truncate(bytes);
                Reply {
                    length,
                    ..answer(body, &range, size)
                }
            }
            Some(Fault::Silent(bytes)) => {
                body.truncate(bytes);
                Reply {
                    length,
                    hangs: true,
                    ..answer(body, &range, size)
                }
            }
            Some(Fault::Status(status)) => Reply::status(status),
            Some(Fault::WholeFile) => Reply::ok(content.clone()),
            Some(Fault::OtherRange) => answer(body, &(range.start + 1..range.end + 1), size),
            Some(Fault::OtherSize) => answer(body, &range, size + 1),
            Some(Fault::ShorterPiece) => {
                body.pop();
                answer(body, &range, size)
            }
            Some(Fault::LongerPiece) => {
                body.push(0);
                answer(body, &range, size)
            }
        }
    }
}

/// A Mac with a model folder, whose clock and disk belong to the test
struct Desk {
    _root: tempfile::TempDir,
    paths: Paths,
    options: Options,
    free: Arc<AtomicU64>,
    /// Seconds that the clock on the wall is ahead
    ahead: Arc<AtomicU64>,
    /// Writing fails from now on.
    is_full: Arc<AtomicBool>,
    /// How many times something keeps the Mac awake right now
    awake: Arc<AtomicUsize>,
    first_link: Option<String>,
}

impl Desk {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path());
        fs::create_dir_all(&paths.lmstudio_models).unwrap();
        Self {
            _root: root,
            paths,
            options: Options {
                // Long enough for a Mac that has much to do
                silence: Duration::from_secs(10),
                first_wait: Duration::from_millis(10),
                longest_wait: Duration::from_millis(100),
                block_bytes: BLOCK,
                tell_every: Duration::from_millis(10),
                ..Options::default()
            },
            free: Arc::new(AtomicU64::new(FREE)),
            ahead: Arc::default(),
            is_full: Arc::default(),
            awake: Arc::default(),
            first_link: None,
        }
    }

    fn open(&self, hub: &Hub) -> Result<Downloads, OpenError> {
        let (free, ahead) = (Arc::clone(&self.free), Arc::clone(&self.ahead));
        let (is_full, awake) = (Arc::clone(&self.is_full), Arc::clone(&self.awake));
        let real = Mac::real();
        let mac = Mac {
            now: Box::new(move || {
                SystemTime::now() + Duration::from_secs(ahead.load(Ordering::Relaxed))
            }),
            free_bytes: Box::new(move |path| {
                assert!(path.exists());
                Ok(free.load(Ordering::Relaxed))
            }),
            write: Box::new(move |file, bytes, position| {
                if is_full.load(Ordering::Relaxed) {
                    return Err(io::ErrorKind::StorageFull.into());
                }
                (real.write)(file, bytes, position)
            }),
            stay_awake: Box::new(move || {
                struct Awake(Arc<AtomicUsize>);
                impl Drop for Awake {
                    fn drop(&mut self) {
                        self.0.fetch_sub(1, Ordering::Relaxed);
                    }
                }
                awake.fetch_add(1, Ordering::Relaxed);
                Box::new(Awake(Arc::clone(&awake)))
            }),
        };
        let setup = Setup {
            models: self.paths.lmstudio_models.clone(),
            hugging_face: HuggingFace::new(hub.server.address(), Timing::default()),
            options: self.options,
            mac,
            first_link: self.first_link.clone(),
        };
        Downloads::start(&self.paths, setup)
    }

    /// Loads everything that the hub has, and returns how it ended.
    fn load(&self, hub: &Hub, format: Format) -> Phase {
        let downloads = self.open(hub).unwrap();
        let id = downloads.add(hub.order(format)).unwrap();
        downloads.wait_for_end(id)
    }

    fn path(&self, path: &str) -> PathBuf {
        self.paths.lmstudio_models.join(path)
    }

    /// All files below the model folder, sorted
    fn files(&self) -> Vec<String> {
        let mut files = Vec::new();
        for path in crate::scan::walk(&self.paths.lmstudio_models, &mut Vec::new()).into_keys() {
            files.push(path.to_str().unwrap().to_owned());
        }
        files
    }

    fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn journal(&self) -> String {
        fs::read_to_string(self.paths.downloads_file()).unwrap()
    }

    /// Whether everything that the list says about the file [`ONE`] is on the disk. Returns how much
    /// that is.
    #[track_caller]
    fn check_list(&self, hub: &Hub) -> u64 {
        let journal = journal::Journal::load(&self.paths.downloads_file()).unwrap();
        let file = &journal.entries[0].files[0];
        let whole = file.blocks.iter().map(|block| file.block(*block, BLOCK));
        let begun = file.begun.iter();
        let begun = begun.map(|(block, bytes)| block * BLOCK..block * BLOCK + bytes);
        let loaded = fs::read(self.path(&format!("maker/Model/{ONE}.part"))).unwrap();
        let content = hub.content(ONE);
        for range in whole.chain(begun) {
            let range = range.start as usize..range.end as usize;
            assert!(loaded[range.clone()] == content[range.clone()], "{range:?}");
        }
        file.loaded_bytes(BLOCK)
    }
}

impl Downloads {
    fn get(&self, id: Id) -> Option<Download> {
        let state = self.state.borrow().clone();
        state
            .downloads
            .into_iter()
            .find(|download| download.id == id)
    }

    fn phase(&self, id: Id) -> Phase {
        self.get(id).unwrap().phase
    }

    #[track_caller]
    fn wait_until(&self, id: Id, is_reached: impl Fn(&Download) -> bool) -> Download {
        let start = Instant::now();
        loop {
            let download = self.get(id);
            if let Some(download) = download.as_ref().filter(|download| is_reached(download)) {
                return download.clone();
            }
            assert!(start.elapsed() < Duration::from_secs(20), "{download:?}");
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[track_caller]
    fn wait_for_end(&self, id: Id) -> Phase {
        let is_over = |download: &Download| {
            matches!(
                download.phase,
                Phase::Done | Phase::Failed(_) | Phase::Paused(_)
            )
        };
        self.wait_until(id, is_over).phase
    }

    #[track_caller]
    fn wait_until_loading(&self, id: Id, bytes: u64) -> Download {
        self.wait_until(id, |download| {
            download.phase == Phase::Loading && download.loaded_bytes >= bytes
        })
    }
}

const ONE: &str = "Model-Q8_0.gguf";
const PARTS: [&str; 2] = [
    "Q8_0/Model-Q8_0-00001-of-00002.gguf",
    "Q8_0/Model-Q8_0-00002-of-00002.gguf",
];

#[test]
fn a_model_with_two_parts() {
    let (desk, hub) = (
        Desk::new(),
        Hub::new(&[(PARTS[0], 45_678), (PARTS[1], 5000)]),
    );
    assert_eq!(desk.load(&hub, Format::Gguf), Phase::Done);
    // Directly in the folder of the repository
    let names = PARTS.map(|path| path.replace("Q8_0/", "maker/Model/"));
    assert_eq!(desk.files(), names);
    for (path, name) in PARTS.iter().zip(&names) {
        assert_eq!(fs::read(desk.path(name)).unwrap(), hub.content(path));
    }
    // One link for all blocks of a file, and every byte once
    assert_eq!(hub.world().links, 2);
    assert_eq!(hub.sent_bytes(), 50_678);
    assert_eq!(hub.server.requests().len(), 2 + 5 + 1);

    let home = Paths::real().unwrap().home;
    let user = home.file_name().unwrap().to_string_lossy().to_lowercase();
    for request in hub.server.requests() {
        let request = request.to_lowercase();
        let mut headers: Vec<&str> = request.trim_end().split("\r\n").skip(1).collect();
        headers.retain(|header| !header.starts_with("range: bytes="));
        headers.sort_unstable();
        let host = format!(
            "host: {}",
            hub.server.address().trim_start_matches("http://")
        );
        assert_eq!(headers, ["accept: */*", &host, "user-agent: reqwest"]);
        assert!(!request.contains(&user));
    }
}

#[test]
fn an_mlx_model_keeps_its_folders() {
    let files = [
        ("README.md", 50),
        ("compat/tokenizer.json", 0),
        ("config.json", 700),
        ("model.safetensors", 25_000),
        ("tokenizer.json", 10_000),
    ];
    let (desk, hub) = (Desk::new(), Hub::new(&files));
    assert_eq!(desk.load(&hub, Format::Mlx), Phase::Done);
    let names = files.map(|(path, _)| format!("maker/Model/{path}"));
    assert_eq!(desk.files(), names);
    for (path, _) in files {
        let content = fs::read(desk.path("maker/Model").join(path)).unwrap();
        assert_eq!(content, hub.content(path), "{path}");
    }
    // Without it, the scanner would not know what the other files are.
    assert_eq!(hub.world().sent[0].0, "config.json");
}

/// Whatever goes wrong once, the file is right in the end.
#[test]
fn every_fault_once() {
    for fault in [
        Fault::Cut(0),
        Fault::Cut(1234),
        Fault::Silent(0),
        Fault::Silent(1234),
        Fault::Status(500),
        Fault::Status(503),
        Fault::Status(429),
    ] {
        let (mut desk, hub) = (Desk::new(), Hub::new(&[(ONE, 95_000)]));
        let is_silent = matches!(fault, Fault::Silent(_));
        if is_silent {
            desk.options.silence = Duration::from_millis(400);
        }
        hub.world().faults = VecDeque::from([fault; 3]);
        assert_eq!(desk.load(&hub, Format::Gguf), Phase::Done, "{fault:?}");
        let content = fs::read(desk.path("maker/Model").join(ONE)).unwrap();
        assert!(content == hub.content(ONE), "{fault:?}");
        // What has arrived before a break is not loaded again.
        let before = match fault {
            Fault::Cut(bytes) | Fault::Silent(bytes) => 3 * bytes as u64,
            _ => 0,
        };
        let sent = hub.sent_bytes();
        // On a slow Mac, a right answer can count as silence too.
        let is_right = sent == 95_000 - before || is_silent && sent > 95_000 - before;
        assert!(is_right, "{fault:?}: {sent}");
    }
}

/// Waiting does not help against these. A link that worked before gets a second chance.
#[test]
fn every_fault_all_the_time() {
    use HuggingFaceError::{NotFound, Unexpected};
    let error = |fault| {
        let (desk, hub) = (Desk::new(), Hub::new(&[(ONE, 95_000)]));
        hub.world().faults = VecDeque::from([]);
        hub.world().always = Some(fault);
        let phase = desk.load(&hub, Format::Gguf);
        let part = format!("maker/Model/{ONE}.part");
        assert_eq!(desk.files(), [part.as_str()], "{fault:?}");
        let written = fs::read(desk.path(&part)).unwrap();
        (phase, written)
    };
    for fault in [
        Fault::WholeFile,
        Fault::OtherRange,
        Fault::ShorterPiece,
        Fault::LongerPiece,
        Fault::Status(403),
        Fault::Status(400),
    ] {
        let (phase, written) = error(fault);
        let is_strange = matches!(phase, Phase::Failed(Problem::HuggingFace(Unexpected(_))));
        assert!(is_strange, "{fault:?}: {phase:?}");
        assert!(written.is_empty(), "{fault:?}");
    }
    let other_size = Phase::Failed(Problem::OtherSize(ONE.to_owned()));
    for fault in [Fault::OtherSize, Fault::Status(416)] {
        assert_eq!(error(fault), (other_size.clone(), Vec::new()));
    }
    let gone = Phase::Failed(Problem::HuggingFace(NotFound));
    assert_eq!(error(Fault::Status(404)), (gone, Vec::new()));
}

#[test]
fn strange_answers_in_the_middle_get_a_new_link() {
    for fault in [
        Fault::WholeFile,
        Fault::OtherRange,
        Fault::OtherSize,
        Fault::ShorterPiece,
        Fault::Status(404),
        Fault::Status(416),
    ] {
        let (mut desk, hub) = (Desk::new(), Hub::new(&[(ONE, 95_000)]));
        desk.options.connections = 1;
        hub.world().pace = Some((5000, Duration::from_millis(5)));
        let downloads = desk.open(&hub).unwrap();
        let id = downloads.add(hub.order(Format::Gguf)).unwrap();
        downloads.wait_until_loading(id, 20_000);
        hub.world().faults = VecDeque::from([fault]);
        assert_eq!(downloads.wait_for_end(id), Phase::Done, "{fault:?}");
        assert_eq!(hub.world().links, 2, "{fault:?}");
        assert_eq!(hub.sent_bytes(), 95_000, "{fault:?}");
    }
}

#[test]
fn problems_that_only_hugging_face_can_solve() {
    let (desk, hub) = (Desk::new(), Hub::new(&[(ONE, 25_000)]));
    let downloads = desk.open(&hub).unwrap();
    let gated = Reply::status(401).with("X-Error-Code", "GatedRepo");
    hub.world().start = Some(gated);
    let id = downloads.add(hub.order(Format::Gguf)).unwrap();
    let failed = |error| Phase::Failed(Problem::HuggingFace(error));
    assert_eq!(downloads.wait_for_end(id), failed(HuggingFaceError::Gated));

    // The state of the repository does not exist any more.
    hub.world().start = Some(Reply::status(404));
    downloads.resume(id).unwrap();
    downloads.wait_until(id, |download| {
        download.phase == failed(HuggingFaceError::NotFound)
    });

    // To another site
    let other = FakeHuggingFace::start(|_| Reply::ok("other"));
    hub.world().start = Some(Reply::redirect(other.address()));
    downloads.resume(id).unwrap();
    let is_strange = |download: &Download| {
        matches!(
            download.phase,
            Phase::Failed(Problem::HuggingFace(HuggingFaceError::Unexpected(_)))
        )
    };
    downloads.wait_until(id, is_strange);
    assert_eq!(other.requests().len(), 0);

    hub.world().start = None;
    downloads.resume(id).unwrap();
    downloads.wait_until(id, |download| download.phase == Phase::Done);
}

#[test]
fn too_many_requests() {
    let (desk, hub) = (Desk::new(), Hub::new(&[(ONE, 95_000)]));
    let downloads = desk.open(&hub).unwrap();
    let busy = Reply::status(429).with("RateLimit", "\"resolvers\";r=0;t=1");
    hub.world().start = Some(busy);
    let start = Instant::now();
    let id = downloads.add(hub.order(Format::Gguf)).unwrap();
    let is_waiting = |download: &Download| {
        matches!(
            download.phase,
            Phase::NoConnection(HuggingFaceError::TooManyRequests { .. })
        )
    };
    let waiting = downloads.wait_until(id, is_waiting);
    assert_eq!(
        (waiting.bytes_per_second, waiting.time_left),
        (Some(0), None)
    );
    hub.world().start = None;
    assert_eq!(downloads.wait_for_end(id), Phase::Done);
    assert!(start.elapsed() >= Duration::from_secs(1));
    // The other connections have not asked at all.
    assert_eq!(hub.world().links, 1);
    assert_eq!(
        hub.server
            .paths()
            .iter()
            .filter(|path| path.contains("/resolve/"))
            .count(),
        2
    );
}

#[test]
fn links_expire_again_and_again() {
    let (desk, hub) = (Desk::new(), Hub::new(&[(ONE, 295_000)]));
    hub.world().pace = Some((5000, Duration::from_millis(3)));
    let downloads = desk.open(&hub).unwrap();
    let id = downloads.add(hub.order(Format::Gguf)).unwrap();
    for bytes in [50_000, 100_000, 200_000] {
        downloads.wait_until_loading(id, bytes);
        let mut world = hub.world();
        world.expired = world.used;
    }
    assert_eq!(downloads.wait_for_end(id), Phase::Done);
    assert_eq!(
        fs::read(desk.path("maker/Model").join(ONE)).unwrap(),
        hub.content(ONE)
    );
    // The old link still works for a piece that has begun, so nothing is loaded twice.
    assert_eq!(hub.sent_bytes(), 295_000);
    assert_eq!(hub.world().links, 4);
}

/// The first link has expired already, for example because a pause was long.
#[test]
fn an_old_link_at_the_start() {
    let (mut desk, hub) = (Desk::new(), Hub::new(&[(ONE, 95_000)]));
    desk.first_link = Some(format!("{}/cdn/0/{ONE}", hub.server.address()));
    assert_eq!(desk.load(&hub, Format::Gguf), Phase::Done);
    assert_eq!(hub.world().links, 1);
    assert_eq!(hub.sent_bytes(), 95_000);
}

/// The same with the real Hugging Face. `LLM_OLD_LINK` is a folder with `link.txt`, which has a
/// signed link that is more than an hour old, and with what the example `download` has loaded from
/// the same address: `models` and `list`. Loads only the last block again.
#[test]
#[ignore = "needs the internet, a finished download and an old link"]
fn an_old_link_of_the_real_hugging_face() {
    let folder = PathBuf::from(std::env::var_os("LLM_OLD_LINK").unwrap());
    let link = fs::read_to_string(folder.join("link.txt"))
        .unwrap()
        .trim()
        .to_owned();
    let paths = Paths {
        lmstudio_models: folder.join("models"),
        app_support: folder.join("list"),
        ..Paths::under(&folder)
    };
    let mut journal = journal::Journal::load(&paths.downloads_file()).unwrap();
    let entry = &mut journal.entries[0];
    let id = entry.id;
    let (path, size) = (
        entry.place(&entry.files[0]).path(),
        entry.files[0].size_bytes,
    );
    let path = paths.lmstudio_models.join(path);
    fs::rename(&path, path.with_added_extension("part")).unwrap();
    entry.stage = journal::Stage::Begun;
    entry.files[0].blocks.pop_last().unwrap();
    let missing = entry.rest_bytes();
    journal.save().unwrap();

    let hugging_face = HuggingFace::real();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let pieces = Pieces::new(&hugging_face).unwrap();
    let answer = runtime.block_on(pieces.get(&Link::parse(&link), 0..1, size));
    println!("The old link alone: {:?}", answer.err());

    let setup = Setup {
        models: paths.lmstudio_models.clone(),
        hugging_face,
        options: Options::default(),
        mac: Mac::real(),
        first_link: Some(link),
    };
    let downloads = Downloads::start(&paths, setup).unwrap();
    downloads.resume(id).unwrap();
    assert_eq!(downloads.wait_for_end(id), Phase::Done);
    println!("Loaded again with a new link: {missing} of {size} bytes, and the checksum is right");
    assert!(path.exists());
}

#[test]
fn a_wrong_checksum_only_costs_its_file() {
    let (desk, hub) = (
        Desk::new(),
        Hub::new(&[(PARTS[0], 25_000), (PARTS[1], 35_000)]),
    );
    let order = hub.order(Format::Gguf);
    let right = hub.content(PARTS[1]);
    hub.world().files.get_mut(PARTS[1]).unwrap()[34_999] ^= 1;
    let downloads = desk.open(&hub).unwrap();
    let id = downloads.add(order).unwrap();
    let wrong = Phase::Failed(Problem::WrongChecksum(PARTS[1].to_owned()));
    assert_eq!(downloads.wait_for_end(id), wrong);
    // Nothing has its final name, and only the wrong file is gone.
    let first = "maker/Model/Model-Q8_0-00001-of-00002.gguf";
    assert_eq!(desk.files(), [format!("{first}.part")]);
    assert_eq!(downloads.get(id).unwrap().loaded_bytes, 25_000);

    hub.world().files.insert(PARTS[1].to_owned(), right);
    hub.world().sent.clear();
    downloads.resume(id).unwrap();
    downloads.wait_until(id, |download| download.phase == Phase::Done);
    assert_eq!(hub.sent_bytes(), 35_000);
    assert_eq!(fs::read(desk.path(first)).unwrap(), hub.content(PARTS[0]));
}

/// Somebody deletes the second file while the first one is loaded again.
#[test]
fn a_file_that_disappears_while_another_one_is_loading() {
    let files = [(PARTS[0], 95_000), (PARTS[1], 35_000)];
    let (desk, hub) = (Desk::new(), Hub::new(&files));
    let order = hub.order(Format::Gguf);
    hub.world().files.get_mut(PARTS[0]).unwrap()[0] ^= 1;
    let downloads = desk.open(&hub).unwrap();
    let id = downloads.add(order).unwrap();
    let wrong = Phase::Failed(Problem::WrongChecksum(PARTS[0].to_owned()));
    assert_eq!(downloads.wait_for_end(id), wrong);

    hub.world().files.get_mut(PARTS[0]).unwrap()[0] ^= 1;
    hub.world().pace = Some((2500, Duration::from_millis(5)));
    downloads.resume(id).unwrap();
    downloads.wait_until_loading(id, 45_000);
    let second = "maker/Model/Model-Q8_0-00002-of-00002.gguf";
    fs::remove_file(desk.path(&format!("{second}.part"))).unwrap();
    assert_eq!(downloads.wait_for_end(id), Phase::Done);
    assert_eq!(fs::read(desk.path(second)).unwrap(), hub.content(PARTS[1]));
}

/// The clock on the wall goes on while the Mac sleeps, but no timer does.
#[test]
fn after_a_long_sleep_everything_starts_anew() {
    let (mut desk, hub) = (Desk::new(), Hub::new(&[(ONE, 295_000)]));
    desk.options.silence = Duration::from_secs(1000);
    desk.options.longest_wait = Duration::from_secs(1000);
    hub.world().pace = Some((5000, Duration::from_millis(3)));
    let downloads = desk.open(&hub).unwrap();
    let id = downloads.add(hub.order(Format::Gguf)).unwrap();
    downloads.wait_until_loading(id, 30_000);

    // Connections that nobody ends
    hub.world().faults = VecDeque::from([Fault::Silent(100); 4]);
    while !hub.world().faults.is_empty() {
        thread::sleep(Duration::from_millis(2));
    }
    thread::sleep(Duration::from_millis(100));
    let links = hub.world().links;
    desk.ahead.fetch_add(2 * 3600, Ordering::Relaxed);
    assert_eq!(downloads.wait_for_end(id), Phase::Done);
    // The old one was not even tried.
    assert_eq!(hub.world().links, links + 1);
    assert_eq!(
        fs::read(desk.path("maker/Model").join(ONE)).unwrap(),
        hub.content(ONE)
    );
}

#[test]
fn clocks() {
    let ahead = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let seconds = Arc::clone(&ahead);
    let mac = Mac {
        now: Box::new(move || {
            let ahead = seconds.load(Ordering::Relaxed);
            let change = Duration::from_secs(ahead.unsigned_abs());
            let now = SystemTime::now();
            if ahead < 0 {
                now - change
            } else {
                now + change
            }
        }),
        ..Mac::real()
    };
    let since = mac.start_clock();
    assert!(mac.passed(&since) < Duration::from_secs(1) && !mac.was_put_back(&since));
    ahead.store(3000, Ordering::Relaxed);
    assert!(mac.passed(&since) >= Duration::from_secs(3000) && !mac.was_put_back(&since));
    // Nobody can say any more how long the Mac was asleep, so a link counts as too old.
    ahead.store(-3000, Ordering::Relaxed);
    assert!(mac.passed(&since) < Duration::from_secs(1) && mac.was_put_back(&since));
}

/// Runs in a process of its own, which is ended by force.
#[test]
#[ignore = "started by another test"]
fn second_process() {
    let Ok(root) = std::env::var("LLM_TEST_DOWNLOAD") else {
        return;
    };
    let (root, address) = root.split_once('|').unwrap();
    let paths = Paths::under(Path::new(root));
    let setup = Setup {
        models: paths.lmstudio_models.clone(),
        hugging_face: HuggingFace::new(address, Timing::default()),
        options: Options {
            reserve_bytes: 0,
            ..Desk::new().options
        },
        mac: Mac::real(),
        first_link: None,
    };
    let downloads = Downloads::start(&paths, setup).unwrap();
    let id = downloads.state.borrow().downloads[0].id;
    downloads.resume(id).unwrap();
    assert_eq!(downloads.wait_for_end(id), Phase::Done);
}

#[test]
fn a_process_that_is_killed_again_and_again() {
    let size = 60 * BLOCK as usize + 1;
    let (desk, hub) = (Desk::new(), Hub::new(&[(ONE, size)]));
    // Only writes the list.
    let downloads = desk.open(&hub).unwrap();
    hub.world().start = Some(Reply::status(404));
    let id = downloads.add(hub.order(Format::Gguf)).unwrap();
    downloads.wait_for_end(id);
    drop(downloads);
    hub.world().start = None;
    // Not a part of a block, so a pause always finds unfinished ones.
    hub.world().pace = Some((1700, Duration::from_millis(20)));

    let home = desk.paths.home.to_str().unwrap();
    let start = || {
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "download::tests::second_process", "--ignored"])
            .env(
                "LLM_TEST_DOWNLOAD",
                format!("{home}|{}", hub.server.address()),
            )
            .stdout(Stdio::null())
            .spawn()
            .unwrap()
    };
    let kills = 5;
    let mut before = 0;
    let mut halves = 0;
    for kill in 1..=kills {
        if kill % 2 == 0 {
            // A pause with unfinished blocks. What it notes must still be true after the next kill.
            let downloads = desk.open(&hub).unwrap();
            downloads.resume(id).unwrap();
            downloads.wait_until_loading(id, before + 5000);
            downloads.pause(id);
            downloads.wait_for_end(id);
            halves += usize::from(desk.journal().contains("\nbegun = "));
            before = desk.check_list(&hub);
        }
        let mut process = start();
        let begin = Instant::now();
        while hub.world().sent.len() < 10 * kill {
            assert!(begin.elapsed() < Duration::from_secs(20));
            thread::sleep(Duration::from_millis(1));
        }
        // SIGKILL
        process.kill().unwrap();
        process.wait().unwrap();
        assert_eq!(desk.files(), [format!("maker/Model/{ONE}.part")]);
        let loaded = desk.check_list(&hub);
        assert!(loaded >= before);
        before = loaded;
    }
    assert!(start().wait().unwrap().success());
    assert_eq!(
        fs::read(desk.path("maker/Model").join(ONE)).unwrap(),
        hub.content(ONE)
    );

    // At most one block for each connection, and for each pause the rest of these blocks
    let pieces = hub.world().sent.len() - 61;
    assert!(pieces <= 4 * (kills + kills / 2), "{pieces}");
    assert!(pieces > 0);
    assert!(halves > 0);
}
