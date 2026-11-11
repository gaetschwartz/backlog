use camino::{Utf8Path, Utf8PathBuf};

use crate::dir::{self, ENTRY_EXTENSION};
use crate::error::Error;
use crate::git::{self, Git};

#[derive(Clone, Debug)]
pub struct Repo {
    pub dir: Utf8PathBuf,
    pub git: Git,
    pub rel: String,
}

impl Repo {
    pub async fn open(dir: &Utf8Path) -> Result<Self, Error> {
        let dir = dir::canonicalize(dir).unwrap_or_else(|_| dir.to_owned());
        let root = git::repo_root(&dir).await?;
        let rel = match dir.strip_prefix(&root) {
            Ok(rel) => rel.as_str().replace('\\', "/"),
            Err(_) => {
                return Err(Error::usage(format!(
                    "{dir} is outside the repository at {root}"
                )));
            }
        };
        Ok(Self {
            dir,
            git: Git::new(root),
            rel,
        })
    }

    pub fn root(&self) -> &Utf8Path {
        self.git.root()
    }

    pub fn scope(&self) -> &str {
        if self.rel.is_empty() { "." } else { &self.rel }
    }

    pub fn entry_rel(&self, id: &str) -> String {
        if self.rel.is_empty() {
            format!("{id}.{ENTRY_EXTENSION}")
        } else {
            format!("{}/{id}.{ENTRY_EXTENSION}", self.rel)
        }
    }
}
