//! Copies one object through this computer: ranged reads, optional decryption and encryption, and
//! a multipart upload. Holds a few read chunks in memory and a few finished parts on disk, never
//! the whole file; only bytes in their final form touch the disk.

use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::StreamExt;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::error::{AppError, AppResult};
use crate::store::s3::adaptive_part_size;
use crate::store::{ObjectMeta, ObjectStore, PutOptions};
use crate::transfer::{CompletedPart, TransferCtx};

const READ_CHUNK: u64 = 8 * 1024 * 1024;
const READ_ATTEMPTS: u32 = 3;
const UPLOAD_PARALLEL: usize = 3;

pub struct Pipe<'a> {
    pub src: &'a dyn ObjectStore,
    pub src_bucket: &'a str,
    pub meta: &'a ObjectMeta,
    pub dst: &'a dyn ObjectStore,
    pub dst_bucket: &'a str,
    pub dst_key: &'a str,
    /// Everything but the body; `if_none_match` is honored.
    pub opts: PutOptions,
    pub decrypt: Option<age::x25519::Identity>,
    pub encrypt: Option<age::x25519::Recipient>,
    pub part_size: u64,
    /// Private to this file; removed at the end.
    pub spool: PathBuf,
    pub cancel: &'a CancellationToken,
    /// Source bytes read since the last call.
    pub on_read: &'a (dyn Fn(u64) + Send + Sync),
}

#[derive(Debug)]
pub struct Written {
    pub size: u64,
    pub etag: Option<String>,
}

impl Pipe<'_> {
    pub async fn run(mut self) -> AppResult<Written> {
        tokio::fs::create_dir_all(&self.spool).await?;
        let r = self.stream().await;
        let _ = tokio::fs::remove_dir_all(&self.spool).await;
        r
    }

    async fn stream(&mut self) -> AppResult<Written> {
        let (chunks_tx, chunks_rx) = mpsc::channel(1);
        let (parts_tx, parts_rx) = mpsc::channel(1);
        let size = self.meta.size.max(0) as u64;
        // Room for what age adds, so the part count still fits.
        let part_size = adaptive_part_size(self.part_size, size + size / 2048 + 4096);
        let out = PartWriter { dir: self.spool.clone(), part_size, number: 0, current: None, total: 0, parts: parts_tx };
        let (decrypt, encrypt) = (self.decrypt.take(), self.encrypt.take());
        let convert = tokio::task::spawn_blocking(move || convert(ChunkReader { chunks: chunks_rx, chunk: Vec::new(), pos: 0 }, decrypt, encrypt, out));

        let (read, uploaded) = tokio::join!(self.read(size, chunks_tx), self.upload(parts_rx));
        // Joined even after a failure: the spool must not be removed under a running writer.
        let converted = convert.await.map_err(|e| AppError::Internal(e.to_string()))?;
        read?;
        match uploaded? {
            Some(etag) => Ok(Written { size: converted?, etag }),
            // The upload saw no last part, so the conversion failed.
            None => Err(converted.err().unwrap_or_else(|| AppError::Internal("copy ended early".into()))),
        }
    }

    async fn read(&self, size: u64, chunks: mpsc::Sender<std::io::Result<Vec<u8>>>) -> AppResult<()> {
        let mut at = 0;
        while at < size {
            let len = READ_CHUNK.min(size - at);
            let got = tokio::select! {
                _ = self.cancel.cancelled() => Err(AppError::Canceled("copy canceled".into())),
                r = self.read_chunk(at, len) => r,
            };
            match got {
                Ok(data) => {
                    // Closed: the other side failed and reports why.
                    if chunks.send(Ok(data)).await.is_err() {
                        return Ok(());
                    }
                }
                Err(e) => {
                    // An error, not an end of file: the converter must not finish a cut-off object.
                    let _ = chunks.send(Err(std::io::Error::other("source read failed"))).await;
                    return Err(e);
                }
            }
            (self.on_read)(len);
            at += len;
        }
        Ok(())
    }

    async fn read_chunk(&self, at: u64, len: u64) -> AppResult<Vec<u8>> {
        let mut attempt = 0;
        loop {
            // Every range is pinned to one version of the source.
            match self.src.read_object_part(self.src_bucket, &self.meta.key, at, len, self.meta.etag.as_deref()).await {
                Err(e) if e.is_retriable() && attempt + 1 < READ_ATTEMPTS => {
                    tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
                    attempt += 1;
                }
                r => return r,
            }
        }
    }

    /// The new etag, or None when the parts stopped before the last one.
    async fn upload(&self, mut parts: mpsc::Receiver<Part>) -> AppResult<Option<Option<String>>> {
        let Some(first) = parts.recv().await else { return Ok(None) };
        if first.last {
            let mut ctx = TransferCtx::new("copy").with_cancel(self.cancel.clone());
            ctx.multipart_threshold = u64::MAX;
            let r = self.dst.put_object(self.dst_bucket, self.dst_key, first.path, self.opts.clone(), ctx).await?;
            return Ok(Some(r.etag));
        }
        // No transfer row either, so the unfinished-uploads cleanup must learn of it here.
        let live = crate::store::live_uploads::register(self.dst_bucket, self.dst_key);
        let id = self.dst.create_multipart_upload(self.dst_bucket, self.dst_key, &self.opts).await?;
        live.set_id(&id);
        let r = self.upload_parts(&id, first, parts).await;
        if !matches!(r, Ok(Some(_))) {
            // Don't leave billable orphan parts behind.
            if let Err(e) = self.dst.abort_multipart_upload(self.dst_bucket, self.dst_key, &id).await {
                tracing::warn!("abort after a failed copy: {e}");
            }
        }
        r
    }

    async fn upload_parts(&self, id: &str, first: Part, parts: mpsc::Receiver<Part>) -> AppResult<Option<Option<String>>> {
        let rest = futures::stream::unfold(parts, |mut rx| async move { rx.recv().await.map(|p| (p, rx)) });
        let mut sent = futures::stream::iter([first])
            .chain(rest)
            .map(|p| async move {
                let etag = self.dst.upload_part_file(self.dst_bucket, self.dst_key, id, p.number, &p.path).await?;
                let _ = tokio::fs::remove_file(&p.path).await;
                Ok::<_, AppError>((CompletedPart { part_number: p.number, etag }, p.last))
            })
            .buffer_unordered(UPLOAD_PARALLEL)
            .boxed();
        let (mut done, mut complete) = (Vec::new(), false);
        loop {
            let next = tokio::select! {
                _ = self.cancel.cancelled() => return Err(AppError::Canceled("copy canceled".into())),
                n = sent.next() => n,
            };
            let Some(part) = next else { break };
            let (part, last) = part?;
            done.push(part);
            complete |= last;
        }
        if !complete {
            return Ok(None);
        }
        done.sort_by_key(|p| p.part_number);
        // Not cancelable: past this point the object either exists whole or not at all.
        self.dst
            .complete_multipart_upload(self.dst_bucket, self.dst_key, id, &done, self.opts.if_none_match.is_some())
            .await
            .map(Some)
    }
}

struct Part {
    number: i32,
    path: PathBuf,
    last: bool,
}

/// Blocking: bytes in, finished parts out. Returns the size written.
fn convert(input: ChunkReader, decrypt: Option<age::x25519::Identity>, encrypt: Option<age::x25519::Recipient>, mut out: PartWriter) -> AppResult<u64> {
    let bad = |e: String| AppError::DecryptionFailed(e);
    let decrypting = decrypt.is_some();
    let mut input: Box<dyn Read> = match &decrypt {
        Some(id) => {
            let d = age::Decryptor::new_buffered(BufReader::new(input)).map_err(|e| bad(format!("age Decryptor: {e}")))?;
            Box::new(d.decrypt(std::iter::once(id as &dyn age::Identity)).map_err(|e| bad(format!("age decrypt: {e}")))?)
        }
        None => Box::new(input),
    };
    let copy_err = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::InvalidData | std::io::ErrorKind::UnexpectedEof if decrypting => bad(format!("age read: {e}")),
        _ => AppError::Io(e.to_string()),
    };
    if let Some(r) = &encrypt {
        let enc = age::Encryptor::with_recipients(std::iter::once(r as &dyn age::Recipient))
            .map_err(|e| AppError::Internal(format!("age Encryptor: {e}")))?;
        let mut w = enc.wrap_output(out)?;
        std::io::copy(&mut input, &mut w).map_err(copy_err)?;
        out = w.finish()?;
    } else {
        std::io::copy(&mut input, &mut out).map_err(copy_err)?;
    }
    Ok(out.finish()?)
}

struct ChunkReader {
    chunks: mpsc::Receiver<std::io::Result<Vec<u8>>>,
    chunk: Vec<u8>,
    pos: usize,
}

impl Read for ChunkReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pos == self.chunk.len() {
            // Freed before waiting for the next one, so only one is held here.
            self.chunk = Vec::new();
            self.pos = 0;
            match self.chunks.blocking_recv() {
                Some(c) => self.chunk = c?,
                None => return Ok(0),
            }
        }
        let n = buf.len().min(self.chunk.len() - self.pos);
        buf[..n].copy_from_slice(&self.chunk[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// Cuts the output into part files. A full part is handed over only when more bytes follow, so
/// the last one is always known.
struct PartWriter {
    dir: PathBuf,
    part_size: u64,
    number: i32,
    current: Option<(BufWriter<std::fs::File>, PathBuf, u64)>,
    total: u64,
    parts: mpsc::Sender<Part>,
}

impl PartWriter {
    fn open(&mut self) -> std::io::Result<()> {
        self.number += 1;
        let path = part_path(&self.dir, self.number);
        self.current = Some((BufWriter::new(std::fs::File::create(&path)?), path, 0));
        Ok(())
    }

    fn hand_over(&mut self, last: bool) -> std::io::Result<()> {
        if let Some((mut f, path, _)) = self.current.take() {
            f.flush()?;
            drop(f);
            self.parts
                .blocking_send(Part { number: self.number, path, last })
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "upload stopped"))?;
        }
        Ok(())
    }

    fn finish(mut self) -> std::io::Result<u64> {
        if self.current.is_none() {
            self.open()?;
        }
        self.hand_over(true)?;
        Ok(self.total)
    }
}

fn part_path(dir: &Path, number: i32) -> PathBuf {
    dir.join(format!("part-{number}"))
}

impl Write for PartWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.current.as_ref().is_some_and(|c| c.2 >= self.part_size) {
            self.hand_over(false)?;
        }
        if self.current.is_none() {
            self.open()?;
        }
        let Some((f, _, len)) = self.current.as_mut() else { return Ok(0) };
        let n = buf.len().min((self.part_size - *len) as usize);
        f.write_all(&buf[..n])?;
        *len += n as u64;
        self.total += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
