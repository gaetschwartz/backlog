use std::collections::{HashMap, HashSet};

use tokio::sync::{Mutex, OnceCell};

use crate::entry::Location;
use crate::error::Error;
use crate::git::BranchTip;
use crate::refs::RemoteStanding;
use crate::repin::Pin;
use crate::repo::Repo;

const ORIGIN_HEAD: &str = "refs/remotes/origin/HEAD";

struct Standing {
    head: String,
    remotes: Vec<BranchTip>,
    head_off_remote: bool,
}

impl Standing {
    async fn load(repo: &Repo) -> Result<Self, Error> {
        let head = repo.git.head_sha().await?;
        let remotes = repo.git.remote_tips().await?;
        let head_off_remote = !remotes.is_empty()
            && RemoteStanding::classify(repo, [head.as_str()], true)
                .await?
                .is_off_remote(&head);
        Ok(Self {
            head,
            remotes,
            head_off_remote,
        })
    }
}

pub struct PinContext<'a> {
    repo: &'a Repo,
    standing: OnceCell<Standing>,
    base: OnceCell<Option<String>>,
    same_blob: Mutex<HashMap<String, bool>>,
}

impl<'a> PinContext<'a> {
    pub fn new(repo: &'a Repo) -> Self {
        Self {
            repo,
            standing: OnceCell::new(),
            base: OnceCell::new(),
            same_blob: Mutex::new(HashMap::new()),
        }
    }

    pub async fn choose(&self, locations: &[Location]) -> Result<Pin, Error> {
        let standing = self
            .standing
            .get_or_try_init(|| Standing::load(self.repo))
            .await?;
        if !standing.head_off_remote {
            return Ok(Pin {
                sha: standing.head.clone(),
                off_remote: false,
            });
        }
        if let Some(base) = self.base(standing).await?
            && self.same_content(base, locations).await?
        {
            return Ok(Pin {
                sha: base.clone(),
                off_remote: false,
            });
        }
        Ok(Pin {
            sha: standing.head.clone(),
            off_remote: true,
        })
    }

    async fn base(&self, standing: &Standing) -> Result<&Option<String>, Error> {
        self.base
            .get_or_try_init(|| remote_base(self.repo, &standing.head, &standing.remotes))
            .await
    }

    async fn same_content(&self, base: &str, locations: &[Location]) -> Result<bool, Error> {
        let mut seen = HashSet::new();
        for location in locations {
            if seen.insert(location.path.as_str()) && !self.same_blob(base, &location.path).await? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    async fn same_blob(&self, base: &str, path: &str) -> Result<bool, Error> {
        let known = self.same_blob.lock().await.get(path).copied();
        if let Some(same) = known {
            return Ok(same);
        }
        let there = self.repo.git.object_id(&format!("{base}:{path}")).await?;
        let here = self.repo.git.object_id(&format!("HEAD:{path}")).await?;
        let same = there.is_some() && there == here;
        self.same_blob.lock().await.insert(path.to_owned(), same);
        Ok(same)
    }
}

async fn remote_base(
    repo: &Repo,
    head: &str,
    remotes: &[BranchTip],
) -> Result<Option<String>, Error> {
    let mut candidates: Vec<String> = Vec::new();
    candidates.extend(repo.git.upstream_of_head().await?);
    candidates.extend(repo.git.symbolic_target(ORIGIN_HEAD).await?);
    candidates.extend(remotes.iter().map(|tip| tip.name.clone()));
    for candidate in candidates {
        let Some(tip) = repo.git.commit_of(&candidate).await? else {
            continue;
        };
        if let Some(base) = repo.git.merge_base(head, &tip).await? {
            return Ok(Some(base));
        }
    }
    Ok(None)
}
