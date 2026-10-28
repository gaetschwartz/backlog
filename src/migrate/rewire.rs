use crate::error::Error;
use crate::migrate::legacy::LegacyConfig;
use crate::repo::Repo;

pub async fn report_plan(
    _repo: &Repo,
    _legacy: Option<&LegacyConfig>,
    _remove_vendored: bool,
) -> Result<(), Error> {
    Ok(())
}

pub async fn apply(
    _repo: &Repo,
    _legacy: Option<&LegacyConfig>,
    _remove_vendored: bool,
) -> Result<(), Error> {
    Ok(())
}
