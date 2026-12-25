//! Loads exact pieces of files, for downloads that go on after a break.

use std::ops::Range;

use reqwest::header::{CONTENT_RANGE, HeaderMap, RANGE};
use reqwest::{Client, Response, Url};

use super::{HuggingFace, HuggingFaceError, RepoId, client, file_url, problem, unexpected};

/// Asks for pieces with one shared client. Unlike everything else in this module, it does not wait
/// by itself: it belongs to the runtime that uses it.
pub(crate) struct Pieces {
    address: Url,
    client: Client,
}

/// An address where a file is. Has no `Debug`, because it must not appear in any log or file: it
/// names the model, and one for a large file is signed.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Link(Url);

impl Link {
    #[cfg(test)]
    pub fn parse(address: &str) -> Self {
        Self(Url::parse(address).unwrap())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PieceError {
    HuggingFace(HuggingFaceError),
    /// The file is not the one that was announced.
    OtherSize,
}

impl<E: Into<HuggingFaceError>> From<E> for PieceError {
    fn from(error: E) -> Self {
        Self::HuggingFace(error.into())
    }
}

/// An answer whose status, range and length are exactly what was asked for
pub(crate) struct Piece {
    response: Response,
    /// Bytes that are still to come
    left: u64,
}

impl Pieces {
    pub fn new(hugging_face: &HuggingFace) -> Result<Self, HuggingFaceError> {
        let address = Url::parse(&hugging_face.address).map_err(unexpected)?;
        // Whoever loads a piece decides how long nothing may arrive.
        let client = client(&address, &hugging_face.timing).build()?;
        Ok(Self { address, client })
    }

    /// The address at Hugging Face, which leads to the content and is always valid
    pub fn start(&self, repo: &RepoId, sha: &str, path: &str) -> Result<Link, HuggingFaceError> {
        file_url(&self.address, repo, sha, path).map(Link)
    }

    /// `range` must not be empty. `size_bytes` is the size of the whole file.
    pub async fn get(
        &self,
        link: &Link,
        range: Range<u64>,
        size_bytes: u64,
    ) -> Result<Piece, PieceError> {
        let bytes = format!("{}-{}", range.start, range.end - 1);
        let request = self.client.get(link.0.clone());
        let response = request
            .header(RANGE, format!("bytes={bytes}"))
            .send()
            .await?;
        match response.status().as_u16() {
            206 => {}
            // It would be the whole file, whatever was asked for.
            200 => return Err(unexpected("the whole file instead of a piece").into()),
            416 => return Err(PieceError::OtherSize),
            status => {
                let error = problem(status, response.headers());
                return Err(error.unwrap_or_else(|| unexpected(status)).into());
            }
        }
        match content_range(response.headers()) {
            Some((found, size)) if found == bytes && size == size_bytes => {}
            Some((_, size)) if size != size_bytes => return Err(PieceError::OtherSize),
            _ => return Err(unexpected("another piece of the file").into()),
        }
        let left = range.end - range.start;
        if response.content_length() != Some(left) {
            return Err(unexpected("a piece with another length").into());
        }
        Ok(Piece { response, left })
    }
}

/// Divides `bytes 0-99/37648` into `0-99` and 37648.
fn content_range(headers: &HeaderMap) -> Option<(&str, u64)> {
    let range = headers.get(CONTENT_RANGE)?.to_str().ok()?;
    let (bytes, size) = range.strip_prefix("bytes ")?.split_once('/')?;
    Some((bytes, size.parse().ok()?))
}

impl Piece {
    /// Where the piece came from in the end. For a large file, this leads directly to the content
    /// and is valid for one hour.
    pub fn link(&self) -> Link {
        Link(self.response.url().clone())
    }

    /// The next bytes, `None` if the piece is complete. Never more than were asked for.
    pub async fn next(&mut self) -> Result<Option<impl AsRef<[u8]> + use<>>, PieceError> {
        if self.left == 0 {
            return Ok(None);
        }
        // An end that comes too early is a broken connection.
        let Some(bytes) = self.response.chunk().await? else {
            return Err(HuggingFaceError::Offline.into());
        };
        let left = self.left.checked_sub(bytes.len() as u64);
        self.left = left.ok_or_else(|| unexpected("more than the piece"))?;
        Ok(Some(bytes))
    }
}
