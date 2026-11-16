use std::collections::HashMap;
use std::io;
use std::process::Stdio;
use std::time::Duration;

use camino::{Utf8Path, Utf8PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex;
use tokio::time::timeout;

const QUERY_TIMEOUT: Duration = Duration::from_secs(30);
const SHA_MIN_HEX_CHARS: usize = 40;

#[derive(Clone, Copy)]
enum Mode {
    Check,
    Blob,
}

impl Mode {
    const fn flag(self) -> &'static str {
        match self {
            Self::Check => "--batch-check",
            Self::Blob => "--batch",
        }
    }
}

struct Process {
    _child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

enum Slot {
    Idle,
    Live(Process),
    Dead,
}

struct Header {
    id: Option<String>,
    kind: Option<String>,
    size: usize,
}

struct Lane<T> {
    mode: Mode,
    slot: Slot,
    cache: HashMap<String, T>,
}

#[derive(Debug)]
pub struct Batch {
    root: Utf8PathBuf,
    check: Mutex<Lane<Option<String>>>,
    blob: Mutex<Lane<Option<String>>>,
}

impl std::fmt::Debug for Lane<Option<String>> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lane").finish_non_exhaustive()
    }
}

fn cacheable(spec: &str) -> bool {
    let head = spec.split(['^', ':']).next().unwrap_or_default();
    head.len() >= SHA_MIN_HEX_CHARS && head.bytes().all(|b| b.is_ascii_hexdigit())
}

fn bad_data(text: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, text.to_owned())
}

fn parse_header(line: &str) -> io::Result<Header> {
    let line = line.trim_end_matches('\n');
    let (rest, last) = line
        .rsplit_once(' ')
        .ok_or_else(|| bad_data("unexpected batch reply"))?;
    if last == "missing" {
        return Ok(Header {
            id: None,
            kind: None,
            size: 0,
        });
    }
    if last == "ambiguous" {
        return Err(bad_data("ambiguous object name"));
    }
    let size = last
        .parse::<usize>()
        .map_err(|_| bad_data("unexpected batch reply"))?;
    let (id, kind) = rest
        .rsplit_once(' ')
        .ok_or_else(|| bad_data("unexpected batch reply"))?;
    Ok(Header {
        id: Some(id.to_owned()),
        kind: Some(kind.to_owned()),
        size,
    })
}

async fn start(root: &Utf8Path, mode: Mode) -> io::Result<Process> {
    let mut child = Command::new("git")
        .args(["-C", root.as_str(), "--literal-pathspecs", "cat-file"])
        .arg(mode.flag())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| bad_data("no batch stdin"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| bad_data("no batch stdout"))?;
    Ok(Process {
        _child: child,
        stdin,
        stdout: BufReader::new(stdout),
    })
}

async fn exchange(
    process: &mut Process,
    spec: &str,
    want_body: bool,
) -> io::Result<(Header, Vec<u8>)> {
    process.stdin.write_all(spec.as_bytes()).await?;
    process.stdin.write_all(b"\n").await?;
    process.stdin.flush().await?;
    let mut line = String::new();
    if process.stdout.read_line(&mut line).await? == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let header = parse_header(&line)?;
    let mut body = Vec::new();
    if want_body && header.kind.is_some() {
        body.resize(header.size + 1, 0);
        process.stdout.read_exact(&mut body).await?;
        body.pop();
    }
    Ok((header, body))
}

impl<T> Lane<T> {
    fn new(mode: Mode) -> Self {
        Self {
            mode,
            slot: Slot::Idle,
            cache: HashMap::new(),
        }
    }

    async fn ask(
        &mut self,
        root: &Utf8Path,
        spec: &str,
        want_body: bool,
    ) -> Option<(Header, Vec<u8>)> {
        if spec.contains('\n') {
            return None;
        }
        if matches!(self.slot, Slot::Idle) {
            self.slot = match start(root, self.mode).await {
                Ok(process) => Slot::Live(process),
                Err(_) => Slot::Dead,
            };
        }
        let Slot::Live(process) = &mut self.slot else {
            return None;
        };
        match timeout(QUERY_TIMEOUT, exchange(process, spec, want_body)).await {
            Ok(Ok(reply)) => Some(reply),
            Ok(Err(_)) | Err(_) => {
                self.slot = Slot::Dead;
                None
            }
        }
    }
}

impl Batch {
    pub fn new(root: Utf8PathBuf) -> Self {
        Self {
            root,
            check: Mutex::new(Lane::new(Mode::Check)),
            blob: Mutex::new(Lane::new(Mode::Blob)),
        }
    }

    pub async fn object_type(&self, spec: &str) -> Option<Option<String>> {
        let mut lane = self.check.lock().await;
        if let Some(known) = lane.cache.get(spec) {
            return Some(known.clone());
        }
        let (header, _) = lane.ask(&self.root, spec, false).await?;
        if cacheable(spec) {
            lane.cache.insert(spec.to_owned(), header.kind.clone());
        }
        Some(header.kind)
    }

    pub async fn object_id(&self, spec: &str) -> Option<Option<String>> {
        let mut lane = self.check.lock().await;
        let (header, _) = lane.ask(&self.root, spec, false).await?;
        Some(header.id)
    }

    pub async fn blob(&self, spec: &str) -> Option<String> {
        let mut lane = self.blob.lock().await;
        if let Some(Some(text)) = lane.cache.get(spec) {
            return Some(text.clone());
        }
        let (header, body) = lane.ask(&self.root, spec, true).await?;
        if header.kind.as_deref() != Some("blob") {
            return None;
        }
        let text = String::from_utf8_lossy(&body).into_owned();
        if cacheable(spec) {
            lane.cache.insert(spec.to_owned(), Some(text.clone()));
        }
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &std::path::Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn fixture() -> (tempfile::TempDir, Batch, String) {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q"]);
        std::fs::write(dir.path().join("a.txt"), b"one\ntwo\n\xff\xfe\n").unwrap();
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-q", "-m", "x"]);
        let sha = git(dir.path(), &["rev-parse", "HEAD"]);
        let root = Utf8PathBuf::from_path_buf(dir.path().to_owned()).unwrap();
        (dir, Batch::new(root), sha)
    }

    #[tokio::test]
    async fn reports_types_and_missing_objects() {
        let (_dir, batch, sha) = fixture();
        assert_eq!(
            batch.object_type(&format!("{sha}^{{commit}}")).await,
            Some(Some("commit".to_owned()))
        );
        assert_eq!(
            batch.object_type(&format!("{sha}:a.txt")).await,
            Some(Some("blob".to_owned()))
        );
        assert_eq!(
            batch.object_type(&format!("{sha}:nope.txt")).await,
            Some(None)
        );
        let absent = "0".repeat(40);
        assert_eq!(
            batch.object_type(&format!("{absent}^{{commit}}")).await,
            Some(None)
        );
    }

    #[tokio::test]
    async fn reports_object_ids_and_missing_objects() {
        let (_dir, batch, sha) = fixture();
        let blob = git(
            std::path::Path::new(batch.root.as_str()),
            &["rev-parse", &format!("{sha}:a.txt")],
        );
        assert_eq!(
            batch.object_id(&format!("{sha}:a.txt")).await,
            Some(Some(blob))
        );
        assert_eq!(
            batch.object_id(&format!("{sha}:nope.txt")).await,
            Some(None)
        );
        assert_eq!(batch.object_id("a\nb").await, None);
    }

    #[tokio::test]
    async fn reads_blobs_including_invalid_utf8_and_stays_in_sync() {
        let (_dir, batch, sha) = fixture();
        let text = batch.blob(&format!("{sha}:a.txt")).await.unwrap();
        assert_eq!(text, "one\ntwo\n\u{fffd}\u{fffd}\n");
        assert_eq!(batch.blob(&format!("{sha}:")).await, None);
        assert_eq!(batch.blob(&format!("{sha}:nope.txt")).await, None);
        assert_eq!(batch.blob(&format!("{sha}:a.txt")).await.unwrap(), text);
    }

    #[tokio::test]
    async fn repeated_queries_are_answered_from_the_cache() {
        let (_dir, batch, sha) = fixture();
        let spec = format!("{sha}:a.txt");
        batch.object_type(&spec).await;
        batch.blob(&spec).await;
        assert!(batch.check.lock().await.cache.contains_key(&spec));
        assert!(batch.blob.lock().await.cache.contains_key(&spec));
        {
            let mut lane = batch.check.lock().await;
            lane.slot = Slot::Dead;
        }
        assert_eq!(
            batch.object_type(&spec).await,
            Some(Some("blob".to_owned()))
        );
    }

    #[tokio::test]
    async fn a_dead_process_reports_no_answer_instead_of_hanging() {
        let (_dir, batch, sha) = fixture();
        batch.check.lock().await.slot = Slot::Dead;
        assert_eq!(batch.object_type(&format!("{sha}:other")).await, None);
        assert_eq!(batch.object_type("a\nb").await, None);
    }
}
