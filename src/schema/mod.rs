pub mod v1;
pub mod v2;

use serde::Deserialize;

pub use self::v2::{Entry, Resolution, Status, Validation};

pub const LATEST: u32 = 2;

pub struct Parsed {
    pub entry: Entry,
    pub schema: u32,
}

#[derive(Deserialize)]
struct Peek {
    schema: Option<u32>,
}

pub(crate) fn describe_parse_error(text: &str, error: &toml::de::Error) -> String {
    match error.span() {
        Some(span) => {
            let line = text
                .get(..span.start)
                .map_or(1, |head| head.matches('\n').count() + 1);
            format!("line {line}: {}", error.message())
        }
        None => error.message().to_owned(),
    }
}

pub fn peek_schema(text: &str) -> Result<u32, String> {
    let peek: Peek = toml::from_str(text).map_err(|e| describe_parse_error(text, &e))?;
    peek.schema.ok_or_else(|| "schema: missing".to_owned())
}

pub fn parse(text: &str) -> Result<Parsed, String> {
    let schema = peek_schema(text)?;
    let fail = |e: toml::de::Error| describe_parse_error(text, &e);
    let entry = match schema {
        1 => {
            let old: v1::EntryV1 = toml::from_str(text).map_err(fail)?;
            let verified = old.seal_valid();
            let mut entry = old.upgrade();
            if verified {
                entry = entry.sealed();
            }
            entry
        }
        2 => toml::from_str::<v2::Entry>(text).map_err(fail)?,
        newer if newer > LATEST => {
            return Err(format!(
                "schema: {newer} is newer than this backlog supports ({LATEST}); run `backlog self update`"
            ));
        }
        other => return Err(format!("schema: unknown schema {other}")),
    };
    Ok(Parsed { entry, schema })
}
