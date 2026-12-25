//! Asks Hugging Face for models, their versions and whether they fit into the memory of this Mac.
//!
//! The only module that reaches the internet. It only reads, without an account and without
//! cookies, and says nothing about the user or this app. It asks nobody but Hugging Face and its
//! hosts for files, always encrypted.
//!
//! **Nothing in an answer is trusted.** Every answer has a maximum size, names and paths are checked
//! before anybody can use them, and an address for the next page is never followed: only its
//! marker is taken.
//!
//! Everything here waits for the network, so call it in `spawn_blocking`.

use std::fmt;
use std::pin::pin;
use std::time::Duration;

use reqwest::header::HeaderMap;
use reqwest::redirect::{Attempt, Policy};
use reqwest::{Client, ClientBuilder, Response, Url};
use serde_json::Value;
use tokio::runtime::Runtime;
use tokio::time;

use crate::control::Cancel;
use crate::http;
use crate::model::Format;

mod files;
mod pieces;
mod verdict;

pub use files::{Checksum, RemoteFile, Version};
pub(crate) use files::{MAX_FILE_BYTES, is_safe, parse_hex};
pub(crate) use pieces::{Link, Piece, PieceError, Pieces};
pub use verdict::{Basis, Checked, Installed, installed, recommended};

pub const ADDRESS: &str = "https://huggingface.co";
/// Names the library, so nobody can tell from it who asks.
const USER_AGENT: &str = "reqwest";

const HITS_PER_PAGE: &str = "20";
const MAX_REDIRECTS: usize = 5;
/// A page of hits has about 200 KB, because each one contains a chat template.
const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;
/// How often a question that waits for the network looks whether somebody still waits for it
const LOOK_EVERY: Duration = Duration::from_millis(100);

/// Without the address: nobody should find in a log what was searched for.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HuggingFaceError {
    /// Or the connection broke off, or nothing came for a while.
    #[error("no connection to Hugging Face")]
    Offline,
    /// Hugging Face does not say whether a model does not exist or is private.
    #[error("Hugging Face does not have this model")]
    NotFound,
    #[error("this model needs an account")]
    Gated,
    #[error("too many requests")]
    TooManyRequests {
        /// How long to wait, if Hugging Face says it
        wait: Option<Duration>,
    },
    #[error("Hugging Face has a problem (status {0})")]
    Server(u16),
    #[error("the repository has neither GGUF nor MLX files")]
    OtherFormat,
    #[error("the description of the model is not usable: {0}")]
    Unreadable(String),
    #[error("unexpected answer: {0}")]
    Unexpected(String),
    /// Nobody waits for the answer any more.
    #[error("cancelled")]
    Cancelled,
}

impl From<reqwest::Error> for HuggingFaceError {
    fn from(error: reqwest::Error) -> Self {
        if error.is_redirect() {
            Self::Unexpected("it leads to another site".to_owned())
        } else {
            Self::Offline
        }
    }
}

fn unexpected(problem: impl fmt::Display) -> HuggingFaceError {
    HuggingFaceError::Unexpected(problem.to_string())
}

/// `owner/name`. Contains only what Hugging Face allows, so both parts can be names of folders.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepoId {
    owner: String,
    name: String,
}

impl RepoId {
    pub fn parse(text: &str) -> Option<Self> {
        let is_valid = |part: &str| {
            let allowed = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte);
            (1..=96).contains(&part.len()) && !part.starts_with('.') && part.bytes().all(allowed)
        };
        let (owner, name) = text.split_once('/')?;
        (is_valid(owner) && is_valid(name)).then(|| Self {
            owner: owner.to_owned(),
            name: name.to_owned(),
        })
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The page of the model, for people
    pub fn page(&self) -> String {
        format!("{ADDRESS}/{self}")
    }
}

impl fmt::Display for RepoId {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        write!(formatter, "{}/{}", self.owner, self.name)
    }
}

/// What somebody has typed or pasted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Query {
    /// All of them must be in the name. `owner/name` finds exactly this model.
    Words(String),
    /// The address of the page of a model
    Model(RepoId),
}

impl Query {
    /// `None` for an empty text and for any other address, which is nobody's business.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let scheme = ["https://", "http://"];
        let address = scheme.iter().find_map(|start| text.strip_prefix(start));
        let rest = address.unwrap_or(text);
        let hosts = ["huggingface.co/", "www.huggingface.co/", "hf.co/"];
        if let Some(path) = hosts.iter().find_map(|host| rest.strip_prefix(host)) {
            let path = path.split(['?', '#']).next()?;
            let mut parts = path.split('/');
            let repo = format!("{}/{}", parts.next()?, parts.next()?);
            return RepoId::parse(&repo).map(Self::Model);
        }
        let is_words = address.is_none() && !text.is_empty();
        is_words.then(|| Self::Words(text.to_owned()))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Order {
    #[default]
    Downloads,
    /// The last change first
    Newest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Search {
    pub query: Query,
    /// Does not matter for a single model.
    pub format: Format,
    pub order: Order,
}

/// Where the next page starts
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cursor(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// Can be empty although there is a next page, because not every hit is usable.
    pub hits: Vec<Hit>,
    pub next: Option<Cursor>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    pub year: u16,
    pub month: u8,
    pub day: u8,
}

impl Date {
    /// The start of `2026-12-09T11:43:14.000Z`
    fn parse(text: &str) -> Option<Self> {
        let mut parts = text.get(..10)?.split('-');
        let date = Self {
            year: parts.next()?.parse().ok()?,
            month: parts.next()?.parse().ok()?,
            day: parts.next()?.parse().ok()?,
        };
        let is_valid = (1..=12).contains(&date.month) && (1..=31).contains(&date.day);
        is_valid.then_some(date)
    }
}

/// A repository with models. Everything that Hugging Face does not say is `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub repo: RepoId,
    /// The state of the repository. Files are only asked for in this state, so they always belong
    /// together, also if somebody changes the repository in the meantime.
    pub sha: String,
    pub format: Format,
    /// How many numbers the model has. A lookup table counts too: 56 billion for Qwen4 35B.
    pub parameters: Option<u64>,
    /// In the last 30 days
    pub downloads: Option<u64>,
    pub likes: Option<u64>,
    /// Last change
    pub updated: Option<Date>,
    /// As Hugging Face writes it, for example `apache-2.0`
    pub license: Option<String>,
    /// Only for people with an account who have agreed to something. This app cannot load it, but
    /// its files are listed.
    pub gated: bool,
}

impl Hit {
    fn new(answer: &Value) -> Result<Self, HuggingFaceError> {
        let text = |name: &str| answer[name].as_str();
        let repo = text("id").and_then(RepoId::parse);
        let is_hash = |sha: &&str| sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit());
        let sha = text("sha").filter(is_hash);
        let (Some(repo), Some(sha)) = (repo, sha) else {
            return Err(unexpected("a model without a name or a version"));
        };

        let tags = answer["tags"].as_array().into_iter().flatten();
        let tags: Vec<&str> = tags.filter_map(Value::as_str).collect();
        // Many GGUF repositories also carry the tag of MLX.
        let (format, numbers) = if tags.contains(&"gguf") {
            (Format::Gguf, &answer["gguf"])
        } else if tags.contains(&"mlx") && tags.contains(&"safetensors") {
            (Format::Mlx, &answer["safetensors"])
        } else {
            return Err(HuggingFaceError::OtherFormat);
        };
        let license = tags.iter().find_map(|tag| tag.strip_prefix("license:"));
        let is_short = |license: &&str| license.len() <= 64 && is_printable(license);

        Ok(Self {
            repo,
            sha: sha.to_owned(),
            format,
            parameters: numbers["total"].as_u64(),
            downloads: answer["downloads"].as_u64(),
            likes: answer["likes"].as_u64(),
            updated: text("lastModified").and_then(Date::parse),
            license: license.filter(is_short).map(str::to_owned),
            // `false`, `"auto"` or `"manual"`
            gated: !matches!(answer["gated"], Value::Null | Value::Bool(false)),
        })
    }
}

/// Everything else could show another text than there is, or be the same name as another one for
/// the disk.
fn is_printable(text: &str) -> bool {
    text.bytes()
        .all(|byte| byte == b' ' || byte.is_ascii_graphic())
}

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub connect: Duration,
    /// Until an answer starts, and between two parts of it
    pub silence: Duration,
    /// For a whole answer
    pub answer: Duration,
    /// For the header of a model, which has 11 to 16 MB
    pub header: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(10),
            silence: Duration::from_secs(20),
            answer: Duration::from_secs(60),
            header: Duration::from_secs(300),
        }
    }
}

#[derive(Debug, Clone)]
pub struct HuggingFace {
    address: String,
    timing: Timing,
    cancel: Cancel,
}

impl HuggingFace {
    /// The address is always [`ADDRESS`], except in tests. It has no default, so a test cannot reach
    /// the internet.
    pub fn new(address: &str, timing: Timing) -> Self {
        #[cfg(test)]
        assert!(address.starts_with("http://127.0.0.1:"));
        Self {
            address: address.to_owned(),
            timing,
            cancel: Cancel::default(),
        }
    }

    /// The real one, only for ignored tests that somebody starts by hand. [`Self::new`] refuses it in
    /// every other test.
    #[cfg(test)]
    pub(crate) fn real() -> Self {
        Self {
            address: ADDRESS.to_owned(),
            timing: Timing::default(),
            cancel: Cancel::default(),
        }
    }

    /// The same client, whose questions end soon after `cancel`, also if nothing arrives at all. So
    /// they do not go on using a slow connection when nobody wants to know any more.
    pub fn until(&self, cancel: &Cancel) -> Self {
        Self {
            cancel: cancel.clone(),
            ..self.clone()
        }
    }

    /// `page` is [`Page::next`] of the page before, for the same search.
    pub fn search(&self, search: &Search, page: Option<&Cursor>) -> Result<Page, HuggingFaceError> {
        let connection = Connection::open(self)?;
        let words = match &search.query {
            Query::Model(repo) => return connection.model(repo),
            Query::Words(words) => words,
        };
        // The search would only find a full name in the chosen format.
        if let (Some(repo), None) = (RepoId::parse(words), page) {
            match connection.model(&repo) {
                Err(HuggingFaceError::NotFound) => {}
                found => return found,
            }
        }
        connection.hits(words, search, page)
    }
}

/// The same rules for every request: who asks, and where an answer may lead.
fn client(address: &Url, timing: &Timing) -> ClientBuilder {
    let start = address.clone();
    let policy = move |attempt: Attempt| {
        if attempt.previous().len() > MAX_REDIRECTS || !is_allowed(attempt.url(), &start) {
            attempt.error("not allowed")
        } else {
            attempt.follow()
        }
    };
    http::client()
        .user_agent(USER_AGENT)
        .referer(false)
        .redirect(Policy::custom(policy))
        .connect_timeout(timing.connect)
}

fn url<'a>(
    address: &Url,
    path: impl IntoIterator<Item = &'a str>,
) -> Result<Url, HuggingFaceError> {
    let mut url = address.clone();
    url.path_segments_mut()
        .map_err(|()| unexpected("an address without a path"))?
        .clear()
        .extend(path);
    Ok(url)
}

/// Of a file in a fixed state of a repository. Leads to another address with the content.
fn file_url(address: &Url, repo: &RepoId, sha: &str, path: &str) -> Result<Url, HuggingFaceError> {
    let start = [repo.owner(), repo.name(), "resolve", sha];
    url(address, start.into_iter().chain(path.split('/')))
}

/// One for each question, for all requests that it needs. Like in [`http`], a shared one could not
/// be dropped safely inside of the runtime of the app.
struct Connection {
    address: Url,
    timing: Timing,
    cancel: Cancel,
    /// Only `None` while it is dropped
    runtime: Option<Runtime>,
    client: Client,
}

impl Drop for Connection {
    fn drop(&mut self) {
        // Without a network, looking up a name can take long, and it cannot be interrupted.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

impl Connection {
    fn open(hugging_face: &HuggingFace) -> Result<Self, HuggingFaceError> {
        let HuggingFace {
            address,
            timing,
            cancel,
        } = hugging_face;
        let address = Url::parse(address).map_err(unexpected)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(unexpected)?;
        let client = client(&address, timing)
            .read_timeout(timing.silence)
            .build()?;
        Ok(Self {
            address,
            timing: *timing,
            cancel: cancel.clone(),
            runtime: Some(runtime),
            client,
        })
    }

    fn go_on(&self) -> Result<(), HuggingFaceError> {
        if self.cancel.is_cancelled() {
            return Err(HuggingFaceError::Cancelled);
        }
        Ok(())
    }

    /// Ends soon after a cancellation, also if nothing arrives.
    fn wait_for<T>(
        &self,
        answer: impl Future<Output = reqwest::Result<T>>,
    ) -> Result<T, HuggingFaceError> {
        self.go_on()?;
        let runtime = self.runtime.as_ref().ok_or(HuggingFaceError::Cancelled)?;
        runtime.block_on(async {
            let mut answer = pin!(answer);
            loop {
                match time::timeout(LOOK_EVERY, answer.as_mut()).await {
                    Ok(answer) => return Ok(answer?),
                    Err(_) => self.go_on()?,
                }
            }
        })
    }

    fn url<'a>(&self, path: impl IntoIterator<Item = &'a str>) -> Result<Url, HuggingFaceError> {
        url(&self.address, path)
    }

    /// Only returns an answer with the status 200, so its content is what was asked for.
    fn get(&self, url: Url, limit: Duration) -> Result<Response, HuggingFaceError> {
        let response = self.wait_for(async { self.client.get(url).timeout(limit).send().await })?;
        match problem(response.status().as_u16(), response.headers()) {
            Some(problem) => Err(problem),
            None => Ok(response),
        }
    }

    /// The next piece of an answer, `None` at its end
    fn next(&self, response: &mut Response) -> Result<Option<Vec<u8>>, HuggingFaceError> {
        let chunk = self.wait_for(response.chunk())?;
        Ok(chunk.map(Vec::from))
    }

    fn read(&self, url: Url) -> Result<(HeaderMap, Vec<u8>), HuggingFaceError> {
        let mut response = self.get(url, self.timing.answer)?;
        let mut bytes = Vec::new();
        while let Some(chunk) = self.next(&mut response)? {
            if bytes.len() + chunk.len() > MAX_ANSWER_BYTES {
                return Err(unexpected("it is too long"));
            }
            bytes.extend(chunk);
        }
        Ok((response.headers().clone(), bytes))
    }

    fn json(&self, url: Url) -> Result<(HeaderMap, Value), HuggingFaceError> {
        let (headers, bytes) = self.read(url)?;
        let value = serde_json::from_slice(&bytes).map_err(|_| unexpected("it is not JSON"))?;
        Ok((headers, value))
    }

    fn list(&self, url: Url) -> Result<(Vec<Value>, Option<Cursor>), HuggingFaceError> {
        match self.json(url)? {
            (headers, Value::Array(entries)) => Ok((entries, next_page(&headers))),
            _ => Err(unexpected("it is not a list")),
        }
    }

    /// A single model, whatever its format is
    fn model(&self, repo: &RepoId) -> Result<Page, HuggingFaceError> {
        let mut url = self.url(["api", "models", repo.owner(), repo.name()])?;
        name_fields(&mut url, &["gguf", "safetensors"]);
        let hit = Hit::new(&self.json(url)?.1)?;
        Ok(Page {
            hits: vec![hit],
            next: None,
        })
    }

    fn hits(
        &self,
        words: &str,
        search: &Search,
        page: Option<&Cursor>,
    ) -> Result<Page, HuggingFaceError> {
        let (filter, numbers) = match search.format {
            Format::Gguf => ("gguf", "gguf"),
            Format::Mlx => ("mlx", "safetensors"),
        };
        let sort = match search.order {
            Order::Downloads => "downloads",
            Order::Newest => "lastModified",
        };
        let mut url = self.url(["api", "models"])?;
        url.query_pairs_mut()
            .append_pair("search", words)
            .append_pair("filter", filter)
            .append_pair("sort", sort)
            .append_pair("limit", HITS_PER_PAGE);
        name_fields(&mut url, &[numbers]);
        go_to(&mut url, page);

        let (entries, next) = self.list(url)?;
        // One strange entry must not hide the others.
        let hits = entries.iter().filter_map(|entry| Hit::new(entry).ok());
        Ok(Page {
            hits: hits.filter(|hit| hit.format == search.format).collect(),
            next,
        })
    }
}

/// Hugging Face only sends fields that are named here. An unknown one is an error.
fn name_fields(url: &mut Url, more: &[&str]) {
    const FIELDS: [&str; 6] = ["sha", "lastModified", "gated", "downloads", "likes", "tags"];
    let mut pairs = url.query_pairs_mut();
    for field in FIELDS.iter().chain(more) {
        pairs.append_pair("expand[]", field);
    }
}

fn go_to(url: &mut Url, page: Option<&Cursor>) {
    if let Some(Cursor(cursor)) = page {
        url.query_pairs_mut().append_pair("cursor", cursor);
    }
}

/// Files are on other hosts than the lists. `start` is the address of Hugging Face, or of the server
/// of a test.
fn is_allowed(url: &Url, start: &Url) -> bool {
    let is_own_host = |host: &str| {
        let ends = ["hf.co", "huggingface.co"];
        let is_below = |end: &str| {
            host.strip_suffix(end)
                .is_some_and(|rest| rest.ends_with('.'))
        };
        host == "huggingface.co" || ends.into_iter().any(is_below)
    };
    let is_hugging_face = url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.host_str().is_some_and(is_own_host);
    is_hugging_face || url.origin() == start.origin()
}

/// `None` if everything is all right.
fn problem(status: u16, headers: &HeaderMap) -> Option<HuggingFaceError> {
    let is_gated = headers
        .get("x-error-code")
        .is_some_and(|code| code == "GatedRepo");
    Some(match status {
        200 => return None,
        _ if is_gated => HuggingFaceError::Gated,
        // 401 is the answer for a repository that does not exist.
        401 | 404 => HuggingFaceError::NotFound,
        429 => HuggingFaceError::TooManyRequests {
            wait: waiting_time(headers),
        },
        500..=599 => HuggingFaceError::Server(status),
        _ => unexpected(format_args!("status {status}")),
    })
}

/// From `ratelimit: "api";r=0;t=246`
fn waiting_time(headers: &HeaderMap) -> Option<Duration> {
    let mut parts = headers.get("ratelimit")?.to_str().ok()?.split(';');
    let seconds = parts.find_map(|part| part.trim().strip_prefix("t="))?;
    seconds.parse().ok().map(Duration::from_secs)
}

/// From `link: <https://…&cursor=…>; rel="next"`
fn next_page(headers: &HeaderMap) -> Option<Cursor> {
    let links = headers.get("link")?.to_str().ok()?;
    let next = links
        .split(", <")
        .find(|link| link.contains("rel=\"next\""))?;
    let (address, _) = next.trim_start_matches('<').split_once('>')?;
    let address = Url::parse(address).ok()?;
    let mut pairs = address.query_pairs();
    let (_, cursor) = pairs.find(|(name, _)| name == "cursor")?;
    Some(Cursor(cursor.into_owned()))
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, TcpListener};
    use std::time::Instant;

    use serde_json::json;

    use super::*;
    use crate::fake_hugging_face::{FakeHuggingFace, Reply};
    use crate::paths::Paths;

    const GGUF: &str = include_str!("../tests/fixtures/hugging_face/search-gguf.json");
    const MLX: &str = include_str!("../tests/fixtures/hugging_face/search-mlx.json");
    const SHA: &str = "a483e9e6cbd595906af30beda3187c2663a1118c";

    pub(super) fn client(server: &FakeHuggingFace) -> HuggingFace {
        let timing = Timing {
            silence: Duration::from_millis(300),
            ..Timing::default()
        };
        HuggingFace::new(server.address(), timing)
    }

    /// Of the model with the recorded lists of files
    pub(super) fn hit(repo: &str, format: Format) -> Hit {
        let tags = match format {
            Format::Gguf => json!(["gguf"]),
            Format::Mlx => json!(["mlx", "safetensors"]),
        };
        Hit::new(&json!({"id": repo, "sha": SHA, "tags": tags})).unwrap()
    }

    fn words(words: &str, format: Format) -> Search {
        Search {
            query: Query::parse(words).unwrap(),
            format,
            order: Order::Downloads,
        }
    }

    fn search(server: &FakeHuggingFace, text: &str) -> Result<Page, HuggingFaceError> {
        client(server).search(&words(text, Format::Gguf), None)
    }

    fn names(page: &Page) -> Vec<String> {
        page.hits.iter().map(|hit| hit.repo.to_string()).collect()
    }

    /// The error if everything is answered like this
    fn error(reply: Reply) -> HuggingFaceError {
        let server = FakeHuggingFace::start(move |_| reply.clone());
        search(&server, "qwen").unwrap_err()
    }

    /// Every request only has the headers that all programs with reqwest send, and nothing about the
    /// user or this app.
    pub(super) fn assert_says_nothing(server: &FakeHuggingFace) {
        let home = Paths::real().unwrap().home;
        let user = home.file_name().unwrap().to_string_lossy().to_lowercase();
        let host = format!("host: {}", server.address().trim_start_matches("http://"));
        for request in server.requests() {
            let request = request.to_lowercase();
            let mut headers: Vec<&str> = request.trim_end().split("\r\n").skip(1).collect();
            headers.sort_unstable();
            assert_eq!(headers, ["accept: */*", &host, "user-agent: reqwest"]);
            for word in [user.as_str(), "llmmanager", "llm-manager", "llm_core"] {
                assert!(!request.contains(word), "{request}");
            }
        }
    }

    #[test]
    fn hits_with_everything_that_is_known() {
        let server = FakeHuggingFace::start(|_| Reply::ok(GGUF));
        let page = search(&server, "qwen3.6 35b & more").unwrap();
        let expected = Hit {
            repo: RepoId::parse("unsloth/Qwen3.6-35B-A3B-GGUF").unwrap(),
            sha: SHA.to_owned(),
            format: Format::Gguf,
            parameters: Some(34_660_610_688),
            downloads: Some(2_253_750),
            likes: Some(1886),
            updated: Some(Date {
                year: 2026,
                month: 4,
                day: 20,
            }),
            license: Some("apache-2.0".to_owned()),
            gated: false,
        };
        assert_eq!(page.hits[1], expected);
        assert_eq!(page.next, None);
        let gated: Vec<bool> = page.hits.iter().map(|hit| hit.gated).collect();
        assert_eq!(gated, [false, false, true]);

        let expected = "/api/models?search=qwen3.6+35b+%26+more&filter=gguf&sort=downloads&limit=20\
            &expand%5B%5D=sha&expand%5B%5D=lastModified&expand%5B%5D=gated&expand%5B%5D=downloads\
            &expand%5B%5D=likes&expand%5B%5D=tags&expand%5B%5D=gguf";
        assert_eq!(server.paths(), [expected]);
    }

    #[test]
    fn mlx_without_gguf_repositories_and_with_missing_fields() {
        let mut list: Vec<Value> = serde_json::from_str(MLX).unwrap();
        list.push(json!({"id": "a/both", "sha": SHA, "tags": ["mlx", "safetensors", "gguf"]}));
        list.push(json!({"id": "a/old", "sha": SHA, "tags": ["mlx"]}));
        let answer = Value::from(list).to_string();
        let server = FakeHuggingFace::start(move |_| Reply::ok(answer.as_str()));
        let mut wanted = words("qwen", Format::Mlx);
        wanted.order = Order::Newest;
        let page = client(&server).search(&wanted, None).unwrap();
        let numbers: Vec<Option<u64>> = page.hits.iter().map(|hit| hit.parameters).collect();
        assert_eq!(numbers, [Some(27_356_728_560), Some(9_409_813_744), None]);
        assert!(page.hits.iter().all(|hit| hit.format == Format::Mlx));
        let path = &server.paths()[0];
        assert!(path.contains("filter=mlx&sort=lastModified&"), "{path}");
        assert!(path.ends_with("&expand%5B%5D=safetensors"), "{path}");
    }

    #[test]
    fn strange_entries_do_not_hide_the_others() {
        let list = json!([
            1,
            {},
            {"id": "no-owner", "sha": SHA, "tags": ["gguf"]},
            {"id": "../..", "sha": SHA, "tags": ["gguf"]},
            {"id": "a/no-version", "tags": ["gguf"]},
            {"id": "a/strange-version", "sha": "../../other", "tags": ["gguf"]},
            {"id": "a/no-tags", "sha": SHA},
            {"id": "a/good", "sha": SHA, "new": {"field": []}, "downloads": "many", "likes": -1,
                "lastModified": "yesterday, or so", "gguf": 7, "gated": "auto",
                "tags": [1, "gguf", "license:\u{1b}[31mred"]},
        ]);
        let server = FakeHuggingFace::start(move |_| Reply::ok(list.to_string()));
        let page = search(&server, "qwen").unwrap();
        let expected = Hit {
            gated: true,
            ..hit("a/good", Format::Gguf)
        };
        assert_eq!(page.hits, [expected]);
    }

    #[test]
    fn pages_go_on_with_the_marker_only() {
        let server = FakeHuggingFace::start(|path| {
            if path.ends_with("&cursor=a%2Bb%3D%3D") {
                return Reply::ok("[]");
            }
            // The address itself is not used, so it does not matter where it leads.
            let link = "<https://example.org/first>; rel=\"prev\", \
                <https://example.org/api?search=other&cursor=a%2Bb%3D%3D>; rel=\"next\"";
            Reply::ok(GGUF).with("Link", link)
        });
        let wanted = words("qwen", Format::Gguf);
        let first = client(&server).search(&wanted, None).unwrap();
        assert_eq!(first.next, Some(Cursor("a+b==".to_owned())));
        let second = client(&server).search(&wanted, first.next.as_ref());
        let empty = Page {
            hits: Vec::new(),
            next: None,
        };
        assert_eq!(second.unwrap(), empty);
        assert!(server.paths()[1].starts_with("/api/models?search=qwen&filter=gguf&"));
    }

    #[test]
    fn a_single_model() {
        let one = |index: usize| {
            let list: Vec<Value> = serde_json::from_str(GGUF).unwrap();
            list[index].to_string()
        };
        let model = one(1);
        let server = FakeHuggingFace::start(move |path| match path.split_once('?').unwrap().0 {
            "/api/models/unsloth/Qwen3.6-35B-A3B-GGUF" => Reply::ok(model.as_str()),
            "/api/models/Qwen/Qwen3.6-35B-A3B" => {
                let answer = json!({"id": "Qwen/Qwen3.6-35B-A3B", "sha": SHA,
                    "tags": ["transformers", "safetensors"]});
                Reply::ok(answer.to_string())
            }
            "/api/models" => Reply::ok(GGUF),
            _ => Reply::status(401),
        });
        let address = "https://huggingface.co/unsloth/Qwen3.6-35B-A3B-GGUF/tree/main?x=1";
        for text in [address, "unsloth/Qwen3.6-35B-A3B-GGUF"] {
            // It is found although the other format was chosen.
            let page = client(&server).search(&words(text, Format::Mlx), None);
            assert_eq!(names(&page.unwrap()), ["unsloth/Qwen3.6-35B-A3B-GGUF"]);
        }
        let original = search(&server, "Qwen/Qwen3.6-35B-A3B");
        assert_eq!(original, Err(HuggingFaceError::OtherFormat));
        // Only words can mean something else.
        assert_eq!(search(&server, "unsloth/qwen").unwrap().hits.len(), 3);
        let missing = search(&server, "https://huggingface.co/unsloth/qwen");
        assert_eq!(missing, Err(HuggingFaceError::NotFound));
    }

    #[test]
    fn what_was_typed() {
        let model = Some(Query::Model(RepoId::parse("a/b-1.5_C").unwrap()));
        for text in [
            "https://huggingface.co/a/b-1.5_C",
            "  http://www.huggingface.co/a/b-1.5_C/blob/main/x.gguf\n",
            "huggingface.co/a/b-1.5_C?library=llama.cpp",
            "hf.co/a/b-1.5_C#files",
        ] {
            assert_eq!(Query::parse(text), model, "{text}");
        }
        for text in ["qwen 3", "a/b", "huggingface.com/a/b"] {
            assert_eq!(Query::parse(text), Some(Query::Words(text.to_owned())));
        }
        for text in [
            "",
            " \n",
            "https://example.org/a/b",
            "https://huggingface.co.example.org/a/b",
            "https://huggingface.co",
            "https://huggingface.co/models?search=qwen",
            "https://huggingface.co/../b",
        ] {
            assert_eq!(Query::parse(text), None, "{text}");
        }
    }

    #[test]
    fn names_of_repositories() {
        let repo = RepoId::parse("mlx-community/Qwen3.8-27B_4bit").unwrap();
        assert_eq!(
            (repo.owner(), repo.name()),
            ("mlx-community", "Qwen3.8-27B_4bit")
        );
        let page = "https://huggingface.co/mlx-community/Qwen3.8-27B_4bit";
        assert_eq!(repo.page(), page);
        assert_eq!(Query::parse(page), Some(Query::Model(repo)));
        let long = format!("a/{}", "b".repeat(97));
        for text in [
            "", "a", "a/", "/a", "a/b/c", "../b", "a/..", ".a/b", "a/b c", "a/ü", "a/b\n", &long,
        ] {
            assert_eq!(RepoId::parse(text), None, "{text}");
        }
    }

    #[test]
    fn errors() {
        use HuggingFaceError::{Gated, NotFound, Offline, Server, TooManyRequests, Unexpected};

        assert_eq!(error(Reply::status(401)), NotFound);
        assert_eq!(error(Reply::status(404)), NotFound);
        let gated = Reply::status(401).with("X-Error-Code", "GatedRepo");
        assert_eq!(error(gated), Gated);
        let busy = Reply::status(429).with("RateLimit", "\"api\";r=0;t=246");
        let wait = Some(Duration::from_secs(246));
        assert_eq!(error(busy), TooManyRequests { wait });
        let busy = Reply::status(429).with("RateLimit", "\"api\";r=0;t=soon");
        assert_eq!(error(busy), TooManyRequests { wait: None });
        assert_eq!(error(Reply::status(500)), Server(500));
        assert_eq!(error(Reply::status(503)), Server(503));

        for reply in [
            Reply::status(400),
            Reply::ok("<html>"),
            Reply::ok("[{\"id\": "),
            Reply::ok("[".repeat(100_000)),
            Reply::ok("{\"error\": \"none\"}"),
            Reply::ok(vec![b' '; MAX_ANSWER_BYTES + 1]),
        ] {
            assert!(matches!(error(reply), Unexpected(_)));
        }

        let cut_off = Reply {
            length: Some(1000),
            ..Reply::ok("[")
        };
        assert_eq!(error(cut_off.clone()), Offline);
        let start = Instant::now();
        let silent = Reply {
            hangs: true,
            ..cut_off
        };
        assert_eq!(error(silent), Offline);
        assert!(start.elapsed() < Duration::from_secs(5));

        let unused = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = format!("http://{}", unused.local_addr().unwrap());
        drop(unused);
        let nobody = HuggingFace::new(&address, Timing::default());
        let result = nobody.search(&words("qwen", Format::Gguf), None);
        assert_eq!(result, Err(Offline));
    }

    #[test]
    fn redirections() {
        let server = FakeHuggingFace::start(|path| match path {
            "/api/models/a/new?again" => {
                Reply::ok(json!({"id": "a/new", "sha": SHA, "tags": ["gguf"]}).to_string())
            }
            _ if path.starts_with("/api/models/a/old") => {
                Reply::redirect("/api/models/a/new?again")
            }
            _ => Reply::redirect(path),
        });
        // A repository that was renamed
        assert_eq!(names(&search(&server, "a/old").unwrap()), ["a/new"]);
        assert!(matches!(
            search(&server, "a/loop"),
            Err(HuggingFaceError::Unexpected(_))
        ));
        assert_eq!(server.requests().len(), 2 + 1 + MAX_REDIRECTS);

        let other = FakeHuggingFace::start(|_| Reply::ok(GGUF));
        for address in [
            other.address(),
            "http://huggingface.co/",
            "file:///etc/hosts",
        ] {
            let refused = error(Reply::redirect(address));
            assert!(
                matches!(refused, HuggingFaceError::Unexpected(_)),
                "{address}"
            );
        }
        assert_eq!(other.requests().len(), 0);
    }

    #[test]
    fn only_hosts_of_hugging_face() {
        let start = Url::parse(ADDRESS).unwrap();
        let allowed = |address: &str| is_allowed(&Url::parse(address).unwrap(), &start);
        for address in [
            "https://huggingface.co/a/b",
            "https://us.aws.cdn.hf.co/a?b",
            "https://cdn-lfs.huggingface.co/a",
            "https://HF.huggingface.co:443/a",
        ] {
            assert!(allowed(address), "{address}");
        }
        for address in [
            "http://huggingface.co/a",
            "http://cdn.hf.co/a",
            "https://huggingface.co:8443/a",
            "https://nothf.co/a",
            "https://hf.co.example.org/a",
            "https://huggingface.co@example.org/a",
            "https://127.0.0.1/a",
        ] {
            assert!(!allowed(address), "{address}");
        }
    }

    #[test]
    fn requests_say_nothing_about_the_user() {
        let server = FakeHuggingFace::start(|path| match path {
            _ if path.contains("cursor") => Reply::ok("[]"),
            _ => Reply::ok(GGUF)
                .with("Set-Cookie", "id=1; Path=/")
                .with("Link", "<http://a/?cursor=2>; rel=\"next\""),
        });
        let page = search(&server, "qwen").unwrap();
        let more = client(&server).search(&words("qwen", Format::Gguf), page.next.as_ref());
        assert!(more.is_ok());

        assert_eq!(server.requests().len(), 2);
        assert_says_nothing(&server);
    }
}
