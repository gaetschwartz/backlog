use std::collections::HashSet;
use std::process::Stdio;
use std::sync::Arc;

use camino::{Utf8Path, Utf8PathBuf};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::Mutex;
use tracing::debug;

use crate::batch::Batch;
use crate::entry::REF_PREFIX;
use crate::error::{Error, GitError};

pub const GREP_REVISIONS_PER_CALL: usize = 200;
const GIT: &str = "git";

#[derive(Debug)]
pub struct Output {
    pub success: bool,
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Clone, Debug)]
pub struct Git {
    root: Utf8PathBuf,
    batch: Arc<Batch>,
    index_paths: Arc<Mutex<Option<Arc<HashSet<String>>>>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinRef {
    pub id: String,
    pub commit: Option<String>,
    pub sha: String,
}

pub struct WorktreeHead {
    pub path: Utf8PathBuf,
    pub head: String,
}

pub struct BranchTip {
    pub name: String,
    pub sha: String,
}

pub struct IndexRecord {
    pub mode: String,
    pub sha: String,
    pub path: String,
}

fn command_text(args: &[&str]) -> String {
    args.join(" ")
}

async fn spawn(mut command: Command, args: &[&str]) -> Result<Output, GitError> {
    debug!(command = %command_text(args), "git");
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = command
        .output()
        .await
        .map_err(|source| GitError::Spawn { source })?;
    Ok(Output {
        success: output.status.success(),
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

async fn spawn_fed(mut command: Command, args: &[&str], input: &[u8]) -> Result<Output, GitError> {
    debug!(command = %command_text(args), "git");
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|source| GitError::Spawn { source })?;
    let stdin = child.stdin.take();
    let feed = async move {
        match stdin {
            Some(mut stdin) => stdin.write_all(input).await,
            None => Ok(()),
        }
    };
    let (fed, output) = tokio::join!(feed, child.wait_with_output());
    let output = output.map_err(|source| GitError::Spawn { source })?;
    if output.status.success()
        && let Err(source) = fed
    {
        return Err(GitError::Spawn { source });
    }
    Ok(Output {
        success: output.status.success(),
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

pub async fn repo_root(dir: &Utf8Path) -> Result<Utf8PathBuf, Error> {
    let mut command = Command::new(GIT);
    command.args(["-C", dir.as_str(), "rev-parse", "--show-toplevel"]);
    let output = spawn(command, &["rev-parse", "--show-toplevel"]).await?;
    if !output.success {
        return Err(Error::NotARepository {
            dir: dir.to_owned(),
            stderr: output.stderr,
        });
    }
    Ok(Utf8PathBuf::from(output.stdout.trim()))
}

impl Git {
    pub fn new(root: Utf8PathBuf) -> Self {
        Self {
            batch: Arc::new(Batch::new(root.clone())),
            index_paths: Arc::default(),
            root,
        }
    }

    pub fn root(&self) -> &Utf8Path {
        &self.root
    }

    pub async fn run(&self, args: &[&str]) -> Result<Output, GitError> {
        let mut command = Command::new(GIT);
        command
            .args([
                "-C",
                self.root.as_str(),
                "-c",
                "core.quotepath=false",
                "--literal-pathspecs",
            ])
            .args(args);
        spawn(command, args).await
    }

    async fn run_fed(&self, args: &[&str], input: &[u8]) -> Result<Output, GitError> {
        let mut command = Command::new(GIT);
        command
            .args([
                "-C",
                self.root.as_str(),
                "-c",
                "core.quotepath=false",
                "--literal-pathspecs",
            ])
            .args(args);
        spawn_fed(command, args, input).await
    }

    pub async fn out(&self, args: &[&str]) -> Result<String, GitError> {
        let output = self.run(args).await?;
        if output.success {
            Ok(output.stdout)
        } else {
            Err(GitError::Failed {
                args: command_text(args),
                stderr: output.stderr,
            })
        }
    }

    pub async fn is_ancestor(&self, ancestor: &str, descendant: &str) -> Result<bool, GitError> {
        let output = self
            .run(&["merge-base", "--is-ancestor", ancestor, descendant])
            .await?;
        match output.code {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(GitError::Failed {
                args: "merge-base --is-ancestor".to_owned(),
                stderr: output.stderr,
            }),
        }
    }

    pub async fn head_sha(&self) -> Result<String, Error> {
        let output = self
            .run(&["rev-parse", "--verify", "--quiet", "HEAD"])
            .await?;
        if output.success {
            Ok(output.stdout.trim().to_owned())
        } else {
            Err(Error::NoCommits)
        }
    }

    pub async fn commit_exists(&self, sha: &str) -> Result<bool, GitError> {
        Ok(self
            .object_type(&format!("{sha}^{{commit}}"))
            .await?
            .is_some())
    }

    pub async fn object_type(&self, spec: &str) -> Result<Option<String>, GitError> {
        if let Some(answer) = self.batch.object_type(spec).await {
            return Ok(answer);
        }
        let output = self.run(&["cat-file", "-t", spec]).await?;
        Ok(output.success.then(|| output.stdout.trim().to_owned()))
    }

    pub async fn blob_at(&self, spec: &str) -> Result<String, GitError> {
        if let Some(text) = self.batch.blob(spec).await {
            return Ok(text);
        }
        self.out(&["cat-file", "blob", spec]).await
    }

    pub async fn index_contains(&self, scope: &str, path: &str) -> Result<bool, GitError> {
        let mut cached = self.index_paths.lock().await;
        if cached.is_none() {
            let text = self.out(&["ls-files", "-z", "--", scope]).await?;
            let paths: HashSet<String> = text
                .split('\0')
                .filter(|item| !item.is_empty())
                .map(str::to_owned)
                .collect();
            *cached = Some(Arc::new(paths));
        }
        Ok(cached.as_ref().is_some_and(|paths| paths.contains(path)))
    }

    pub async fn pin_refs(&self) -> Result<Vec<PinRef>, GitError> {
        let text = self
            .out(&[
                "for-each-ref",
                "--format=%(refname) %(objectname)",
                REF_PREFIX,
            ])
            .await?;
        let mut refs = Vec::with_capacity(text.lines().count());
        for line in text.lines() {
            let Some((name, sha)) = line.split_once(' ') else {
                continue;
            };
            let Some(rest) = name.strip_prefix(REF_PREFIX) else {
                continue;
            };
            let mut parts = rest.split('/');
            let id = parts.next().unwrap_or_default().to_owned();
            let commit = parts.next().map(str::to_owned);
            refs.push(PinRef {
                id,
                commit,
                sha: sha.to_owned(),
            });
        }
        Ok(refs)
    }

    pub async fn update_ref(&self, name: &str, target: &str) -> Result<(), GitError> {
        self.out(&["update-ref", name, target]).await.map(drop)
    }

    pub async fn delete_ref(&self, name: &str) -> Result<(), GitError> {
        self.out(&["update-ref", "-d", name]).await.map(drop)
    }

    pub async fn delete_ref_checked(&self, name: &str, expected: &str) -> Result<(), GitError> {
        self.out(&["update-ref", "-d", name, expected])
            .await
            .map(drop)
    }

    pub async fn worktree_heads(&self) -> Result<Vec<WorktreeHead>, GitError> {
        let text = self.out(&["worktree", "list", "--porcelain"]).await?;
        let mut heads = Vec::new();
        for block in text.split("\n\n") {
            let mut path = None;
            let mut head = None;
            for line in block.lines() {
                if let Some(rest) = line.strip_prefix("worktree ") {
                    path = Some(rest);
                } else if let Some(rest) = line.strip_prefix("HEAD ") {
                    head = Some(rest);
                }
            }
            if let (Some(path), Some(head)) = (path, head) {
                heads.push(WorktreeHead {
                    path: Utf8PathBuf::from(path),
                    head: head.to_owned(),
                });
            }
        }
        Ok(heads)
    }

    pub async fn branch_tips(&self) -> Result<Vec<BranchTip>, GitError> {
        let text = self
            .out(&[
                "for-each-ref",
                "--format=%(refname) %(objectname)",
                "refs/heads",
            ])
            .await?;
        Ok(text
            .lines()
            .filter_map(|line| line.split_once(' '))
            .map(|(name, sha)| BranchTip {
                name: name.to_owned(),
                sha: sha.to_owned(),
            })
            .collect())
    }

    pub async fn remote_tips(&self) -> Result<Vec<BranchTip>, GitError> {
        let text = self
            .out(&[
                "for-each-ref",
                "--format=%(refname) %(objectname) %(symref)",
                "refs/remotes",
            ])
            .await?;
        Ok(text
            .lines()
            .filter_map(|line| {
                let mut fields = line.split(' ');
                let (name, sha, symref) = (fields.next()?, fields.next()?, fields.next());
                symref.is_none_or(str::is_empty).then(|| BranchTip {
                    name: name.to_owned(),
                    sha: sha.to_owned(),
                })
            })
            .collect())
    }

    pub async fn commits_off_remote(&self, commits: &[&str]) -> Result<HashSet<String>, GitError> {
        if commits.is_empty() {
            return Ok(HashSet::new());
        }
        let mut input = String::with_capacity(commits.len() * (commits[0].len() + 1));
        for commit in commits {
            input.push_str(commit);
            input.push('\n');
        }
        let args = ["rev-list", "--stdin", "--not", "--remotes"];
        let output = self.run_fed(&args, input.as_bytes()).await?;
        if !output.success {
            return Err(GitError::Failed {
                args: command_text(&args),
                stderr: output.stderr,
            });
        }
        let wanted: HashSet<&str> = commits.iter().copied().collect();
        Ok(output
            .stdout
            .lines()
            .filter(|line| wanted.contains(line))
            .map(str::to_owned)
            .collect())
    }

    pub async fn merge_base(&self, a: &str, b: &str) -> Result<Option<String>, GitError> {
        let output = self.run(&["merge-base", a, b]).await?;
        match output.code {
            Some(0) => Ok(Some(output.stdout.trim().to_owned())),
            Some(1) => Ok(None),
            _ => Err(GitError::Failed {
                args: "merge-base".to_owned(),
                stderr: output.stderr,
            }),
        }
    }

    pub async fn commit_of(&self, spec: &str) -> Result<Option<String>, GitError> {
        let output = self
            .run(&[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{spec}^{{commit}}"),
            ])
            .await?;
        Ok(output.success.then(|| output.stdout.trim().to_owned()))
    }

    pub async fn object_id(&self, spec: &str) -> Result<Option<String>, GitError> {
        if let Some(Some(id)) = self.batch.object_id(spec).await {
            return Ok(Some(id));
        }
        let output = self
            .run(&["rev-parse", "--verify", "--quiet", spec])
            .await?;
        Ok(output.success.then(|| output.stdout.trim().to_owned()))
    }

    pub async fn upstream_of_head(&self) -> Result<Option<String>, GitError> {
        let branch = self.run(&["symbolic-ref", "--quiet", "HEAD"]).await?;
        if !branch.success {
            return Ok(None);
        }
        let upstream = self
            .out(&["for-each-ref", "--format=%(upstream)", branch.stdout.trim()])
            .await?;
        let upstream = upstream.trim();
        Ok(
            (!upstream.is_empty() && upstream.starts_with("refs/remotes/"))
                .then(|| upstream.to_owned()),
        )
    }

    pub async fn symbolic_target(&self, name: &str) -> Result<Option<String>, GitError> {
        let output = self.run(&["symbolic-ref", "--quiet", name]).await?;
        Ok(output.success.then(|| output.stdout.trim().to_owned()))
    }

    pub async fn stash_commits(&self) -> Result<Vec<String>, GitError> {
        let text = self.out(&["stash", "list", "--format=%H"]).await?;
        Ok(text.lines().map(str::to_owned).collect())
    }

    pub async fn names_in_tree(
        &self,
        revision: &str,
        rel_dir: &str,
    ) -> Result<Vec<String>, GitError> {
        let mut args = vec!["ls-tree", "--name-only", "-z", revision];
        let dir = format!("{rel_dir}/");
        if !rel_dir.is_empty() {
            args.push(&dir);
        }
        let output = self.run(&args).await?;
        if !output.success {
            return Ok(Vec::new());
        }
        Ok(output
            .stdout
            .split(' ')
            .filter(|item| !item.is_empty())
            .map(|item| {
                item.rsplit_once('/')
                    .map_or(item, |(_, name)| name)
                    .to_owned()
            })
            .collect())
    }

    pub async fn names_in_index(&self, rel_dir: &str) -> Result<Vec<String>, GitError> {
        let scope = if rel_dir.is_empty() { "." } else { rel_dir };
        let text = self.out(&["ls-files", "-z", "--", scope]).await?;
        Ok(text
            .split(' ')
            .filter(|item| !item.is_empty())
            .filter_map(|item| {
                let (parent, name) = item.rsplit_once('/').unwrap_or(("", item));
                (parent == rel_dir).then(|| name.to_owned())
            })
            .collect())
    }

    pub async fn all_revisions(&self) -> Result<Vec<String>, GitError> {
        let mut revisions: Vec<String> = Vec::new();
        for sha in self
            .branch_tips()
            .await?
            .into_iter()
            .map(|tip| tip.sha)
            .chain(self.worktree_heads().await?.into_iter().map(|w| w.head))
        {
            if !revisions.contains(&sha) {
                revisions.push(sha);
            }
        }
        Ok(revisions)
    }

    pub async fn other_revisions(&self) -> Result<Vec<String>, GitError> {
        let current = self.run(&["symbolic-ref", "--quiet", "HEAD"]).await?;
        let own_branch = current.success.then(|| current.stdout.trim().to_owned());
        let mut revisions: Vec<String> = Vec::new();
        let tips = self.branch_tips().await?;
        let heads = self.worktree_heads().await?;
        let others = tips
            .into_iter()
            .filter(|tip| Some(&tip.name) != own_branch.as_ref())
            .map(|tip| tip.sha)
            .chain(
                heads
                    .into_iter()
                    .filter(|w| w.path != self.root)
                    .map(|w| w.head),
            );
        for sha in others {
            if !revisions.contains(&sha) {
                revisions.push(sha);
            }
        }
        Ok(revisions)
    }

    pub async fn revisions_naming(
        &self,
        rel_path: &str,
        commit: &str,
        revisions: &[String],
    ) -> Result<bool, Error> {
        for chunk in revisions.chunks(GREP_REVISIONS_PER_CALL) {
            let mut args: Vec<&str> = vec!["grep", "--quiet", "--fixed-strings", "-e", commit];
            args.extend(chunk.iter().map(String::as_str));
            args.extend(["--", rel_path]);
            let output = self.run(&args).await?;
            match output.code {
                Some(0) => return Ok(true),
                Some(1) => {}
                _ => {
                    return Err(GitError::Failed {
                        args: "grep".to_owned(),
                        stderr: output.stderr,
                    }
                    .into());
                }
            }
        }
        Ok(false)
    }

    pub async fn index_records(&self, scope: &str) -> Result<Vec<IndexRecord>, GitError> {
        let text = self
            .out(&["ls-files", "--stage", "-z", "--", scope])
            .await?;
        let mut records = Vec::new();
        for item in text.split('\0').filter(|item| !item.is_empty()) {
            let Some((meta, path)) = item.split_once('\t') else {
                continue;
            };
            let mut fields = meta.split(' ');
            let (Some(mode), Some(sha)) = (fields.next(), fields.next()) else {
                continue;
            };
            records.push(IndexRecord {
                mode: mode.to_owned(),
                sha: sha.to_owned(),
                path: path.to_owned(),
            });
        }
        Ok(records)
    }

    pub async fn blob(&self, sha: &str) -> Result<String, GitError> {
        self.blob_at(sha).await
    }

    pub async fn common_dir(&self) -> Result<Utf8PathBuf, GitError> {
        let text = self
            .out(&["rev-parse", "--path-format=absolute", "--git-common-dir"])
            .await?;
        Ok(Utf8PathBuf::from(text.trim()))
    }
}

impl From<GitError> for Error {
    fn from(source: GitError) -> Self {
        Self::Git { source }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const LINES: usize = 5_000;

    #[tokio::test]
    async fn input_and_output_larger_than_the_pipe_buffers_do_not_deadlock() {
        let dir = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(dir.path().to_owned()).unwrap();
        let init = std::process::Command::new(GIT)
            .args(["-C", root.as_str(), "init", "-q"])
            .status()
            .unwrap();
        assert!(init.success());
        let input = format!("{}\n", "1".repeat(40)).repeat(LINES);
        let git = Git::new(root);
        let output = tokio::time::timeout(
            Duration::from_secs(30),
            git.run_fed(&["cat-file", "--batch-check"], input.as_bytes()),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(output.success);
        assert_eq!(output.stdout.lines().count(), LINES);
    }
}
