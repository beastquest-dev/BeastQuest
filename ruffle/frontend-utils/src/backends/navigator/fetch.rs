use crate::backends::navigator::cache::CacheWriter;
use crate::backends::navigator::spawn_tokio;
use async_io::Timer;
use reqwest::header::{self, HeaderMap, HeaderValue};
use reqwest::{Response as ReqwestResponse, StatusCode};
use ruffle_core::backend::navigator::{OwnedFuture, SuccessResponse};
use ruffle_core::loader::Error;
use ruffle_core::swf::Encoding;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// BeastQuest: how often one `GET` may be asked for again, failed connections and downloads
/// cut off partway together.
pub const RETRIES: u32 = 2;
/// How long to wait before asking again.
pub const RETRY_DELAY: Duration = Duration::from_millis(750);

/// FNV-1a over a body, whatever pieces it arrives in.
#[derive(Clone, Copy, PartialEq, Eq)]
struct BodyHash(u64);

impl BodyHash {
    const EMPTY: Self = Self(0xcbf2_9ce4_8422_2325);

    fn add(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

/// The start of a body that is being sent again: checked against what was read before, and
/// not handed out a second time.
struct Replay {
    left: u64,
    hash: BodyHash,
}

/// BeastQuest: a body coming from the network. When the connection drops partway, a `GET` is
/// asked for again and reading goes on where it stopped. A file that changed in between is an
/// error, as the two halves wouldn't belong together.
pub struct Download {
    client: reqwest::Client,
    /// What to send again after a cut-off; `None`: never ask twice (a `POST`).
    request: Option<reqwest::Request>,
    retries: u32,
    /// `None` once the download has failed.
    response: Option<ReqwestResponse>,
    etag: Option<HeaderValue>,
    last_modified: Option<HeaderValue>,
    /// The whole body's length, when the server gave one.
    total: Option<u64>,
    /// What has been handed out so far.
    received: u64,
    received_hash: BodyHash,
    replay: Option<Replay>,
}

impl Download {
    pub fn new(
        client: reqwest::Client,
        request: Option<reqwest::Request>,
        retries: u32,
        response: ReqwestResponse,
    ) -> Self {
        Self {
            client,
            request,
            retries,
            etag: response.headers().get(header::ETAG).cloned(),
            last_modified: response.headers().get(header::LAST_MODIFIED).cloned(),
            total: response.content_length(),
            response: Some(response),
            received: 0,
            received_hash: BodyHash::EMPTY,
            replay: None,
        }
    }

    /// The next bytes not handed out yet, or `None` when all of the body has been.
    async fn next(&mut self) -> Result<Option<Vec<u8>>, Error> {
        loop {
            let Some(response) = &mut self.response else {
                return Err(Error::FetchError("The download has failed".to_string()));
            };
            let result = response.chunk().await;
            let all_here = self.replay.is_none() && self.total == Some(self.received);
            let cut_off = match result {
                Ok(Some(bytes)) => match self.take_new(&bytes) {
                    Ok([]) => continue,
                    Ok(new) => return Ok(Some(new.to_vec())),
                    Err(e) => {
                        self.response = None;
                        return Err(e);
                    }
                },
                Ok(None)
                    if all_here
                        || self.request.is_none()
                        || (self.replay.is_none() && self.total.is_none()) =>
                {
                    return Ok(None);
                }
                Err(_) if all_here => return Ok(None),
                Ok(None) => "the body ended early".to_string(),
                Err(e) => e.to_string(),
            };
            self.response = None;
            self.response = Some(self.ask_again(cut_off).await?);
        }
    }

    /// The part of `bytes` that hasn't been handed out before, counted as handed out.
    fn take_new<'a>(&mut self, mut bytes: &'a [u8]) -> Result<&'a [u8], Error> {
        if let Some(replay) = &mut self.replay {
            let (old, new) = bytes.split_at(replay.left.min(bytes.len() as u64) as usize);
            replay.hash.add(old);
            replay.left -= old.len() as u64;
            if replay.left == 0 {
                if replay.hash != self.received_hash {
                    return Err(changed());
                }
                self.replay = None;
            }
            bytes = new;
        }
        self.received += bytes.len() as u64;
        if self.request.is_some() && self.total.is_some_and(|total| self.received > total) {
            return Err(changed());
        }
        self.received_hash.add(bytes);
        Ok(bytes)
    }

    /// Asks for the rest of a body that was cut off, or for all of it where the server can't
    /// send just the rest.
    async fn ask_again(&mut self, mut cut_off: String) -> Result<ReqwestResponse, Error> {
        loop {
            let request = self.request.as_ref().filter(|_| self.retries > 0);
            let Some(mut request) = request.and_then(|request| request.try_clone()) else {
                return Err(Error::FetchError(cut_off));
            };
            self.retries -= 1;
            tracing::warn!(
                "The download of {} was cut off after {} bytes: {cut_off}; asking again",
                request.url(),
                self.received
            );
            Timer::after(RETRY_DELAY).await;

            // Only a strong ETag promises that the rest fits what is already here. Without a
            // length the body may have been decompressed, and its bytes aren't the server's.
            let rest_only = self
                .etag
                .as_ref()
                .filter(|etag| etag.as_bytes().starts_with(b"\""))
                .filter(|_| self.received > 0 && self.total.is_some());
            if let Some(etag) = rest_only {
                let range = HeaderValue::from_str(&format!("bytes={}-", self.received))
                    .expect("a number is a valid header value");
                request.headers_mut().insert(header::RANGE, range);
                request.headers_mut().insert(header::IF_RANGE, etag.clone());
            }
            let rest_only = rest_only.is_some();

            let client = self.client.clone();
            let response = match spawn_tokio(async move { client.execute(request).await }).await {
                Ok(response) => response,
                Err(e) => {
                    cut_off = e.to_string();
                    continue;
                }
            };
            let headers = response.headers();
            match response.status() {
                StatusCode::PARTIAL_CONTENT if rest_only => {
                    if !self.is_the_rest(headers) {
                        return Err(changed());
                    }
                    self.replay = None;
                }
                StatusCode::OK => {
                    if !self.is_same_file(headers, response.content_length()) {
                        return Err(changed());
                    }
                    self.replay = (self.received > 0).then_some(Replay {
                        left: self.received,
                        hash: BodyHash::EMPTY,
                    });
                }
                // The file is now shorter than what is already here.
                StatusCode::RANGE_NOT_SATISFIABLE if rest_only => return Err(changed()),
                status => {
                    cut_off = format!("Got {status}");
                    continue;
                }
            }
            return Ok(response);
        }
    }

    /// Whether a `206` carries on from the last byte received, in the same file.
    fn is_the_rest(&self, headers: &HeaderMap) -> bool {
        let range = headers
            .get(header::CONTENT_RANGE)
            .and_then(|range| range.to_str().ok())
            .and_then(|range| range.strip_prefix("bytes "))
            .and_then(|range| range.split_once('/'));
        let Some((range, total)) = range else {
            return false;
        };
        let start = range
            .split_once('-')
            .and_then(|(start, _)| start.parse().ok());
        // A `206` may leave out `Last-Modified`, but not the `ETag`.
        let last_modified = headers.get(header::LAST_MODIFIED);
        start == Some(self.received)
            && (total == "*" || total.parse().ok() == self.total)
            && headers.get(header::ETAG) == self.etag.as_ref()
            && (last_modified.is_none() || last_modified == self.last_modified.as_ref())
    }

    /// Whether a `200` is, by its headers, the file that was being read. `Replay` checks the
    /// bytes themselves.
    fn is_same_file(&self, headers: &HeaderMap, total: Option<u64>) -> bool {
        headers.get(header::ETAG) == self.etag.as_ref()
            && headers.get(header::LAST_MODIFIED) == self.last_modified.as_ref()
            && (total.is_none() || self.total.is_none() || total == self.total)
    }
}

fn changed() -> Error {
    Error::FetchError("The file changed on the server while it was being downloaded".to_string())
}

pub enum ResponseBody {
    /// The response's body comes from a file.
    File(Result<Vec<u8>, std::io::Error>),

    /// The response's body comes from the network.
    ///
    /// This has to be stored in shared ownership so that we can return
    /// owned futures. A synchronous lock is used here as we do not
    /// expect contention on this lock.
    Network(Arc<Mutex<Download>>),
}

pub struct Response {
    pub url: String,
    pub response_body: ResponseBody,
    pub text_encoding: Option<&'static Encoding>,
    pub status: u16,
    pub redirected: bool,
    /// AQW build: collects a network body for the disk cache as it is read (see `cache.rs`).
    pub cache: Option<Arc<Mutex<Option<CacheWriter>>>>,
}

/// AQW build: hands a chunk of a network body to the cache's writer, if there is one.
/// `None` is the end of the body, which stores it.
fn cache_chunk(cache: &Option<Arc<Mutex<Option<CacheWriter>>>>, chunk: Option<&[u8]>) {
    let Some(cache) = cache else {
        return;
    };
    let mut writer = cache.lock().expect("cache writer lock");
    match chunk {
        Some(chunk) => {
            if writer.as_mut().is_some_and(|writer| !writer.push(chunk)) {
                *writer = None;
            }
        }
        None => {
            if let Some(writer) = writer.take() {
                writer.finish();
            }
        }
    }
}

impl SuccessResponse for Response {
    fn url(&self) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Borrowed(&self.url)
    }

    fn set_url(&mut self, url: String) {
        self.url = url;
    }

    #[expect(clippy::await_holding_lock)]
    fn body(self: Box<Self>) -> OwnedFuture<Vec<u8>, Error> {
        match self.response_body {
            ResponseBody::File(file) => {
                Box::pin(async move { file.map_err(|e| Error::FetchError(e.to_string())) })
            }
            ResponseBody::Network(response) => {
                let cache = self.cache;
                Box::pin(async move {
                    let mut download = response
                        .lock()
                        .expect("working lock during fetch body read");
                    let mut body = Vec::new();
                    while let Some(chunk) = download.next().await? {
                        body.extend_from_slice(&chunk);
                    }
                    cache_chunk(&cache, Some(&body));
                    cache_chunk(&cache, None);
                    Ok(body)
                })
            }
        }
    }

    fn text_encoding(&self) -> Option<&'static Encoding> {
        self.text_encoding
    }

    fn status(&self) -> u16 {
        self.status
    }

    fn redirected(&self) -> bool {
        self.redirected
    }

    #[expect(clippy::await_holding_lock)]
    fn next_chunk(&mut self) -> OwnedFuture<Option<Vec<u8>>, Error> {
        match &mut self.response_body {
            ResponseBody::File(file) => {
                let res = file
                    .as_mut()
                    .map(std::mem::take)
                    .map_err(|e| Error::FetchError(e.to_string()));

                Box::pin(async move {
                    match res {
                        Ok(bytes) if !bytes.is_empty() => Ok(Some(bytes)),
                        Ok(_) => Ok(None),
                        Err(e) => Err(e),
                    }
                })
            }
            ResponseBody::Network(response) => {
                let response = response.clone();
                let cache = self.cache.clone();
                Box::pin(async move {
                    let lock = response.try_lock();
                    if matches!(lock, Err(std::sync::TryLockError::WouldBlock)) {
                        return Err(Error::FetchError(
                            "Concurrent read operations on the same stream are not supported."
                                .to_string(),
                        ));
                    }

                    let chunk = lock.expect("desktop network lock").next().await?;
                    cache_chunk(&cache, chunk.as_deref());
                    Ok(chunk)
                })
            }
        }
    }

    fn expected_length(&self) -> Result<Option<u64>, Error> {
        match &self.response_body {
            ResponseBody::File(file) => Ok(file.as_ref().map(|file| file.len() as u64).ok()),
            ResponseBody::Network(response) => {
                Ok(response.lock().expect("no recursive locks").total)
            }
        }
    }
}
