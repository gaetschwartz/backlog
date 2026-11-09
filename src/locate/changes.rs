use std::collections::{HashMap, HashSet};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub renames: HashMap<String, String>,
    pub deleted: HashSet<String>,
}

pub fn parse_name_status(text: &str) -> Changes {
    let mut changes = Changes::default();
    let mut fields = text.split('\0').filter(|field| !field.is_empty());
    while let Some(status) = fields.next() {
        match status.chars().next() {
            Some('R') => {
                if let (Some(from), Some(to)) = (fields.next(), fields.next()) {
                    changes.renames.insert(from.to_owned(), to.to_owned());
                }
            }
            Some('C') => {
                fields.next();
                fields.next();
            }
            Some('D') => {
                if let Some(path) = fields.next() {
                    changes.deleted.insert(path.to_owned());
                }
            }
            _ => {
                fields.next();
            }
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_renames_deletes_and_skips_the_rest() {
        let changes =
            parse_name_status("R100\0a.txt\0sub/b.txt\0M\0c.rs\0D\0d.rs\0A\0e.rs\0C75\0x\0y\0");
        assert_eq!(
            changes.renames,
            HashMap::from([("a.txt".to_owned(), "sub/b.txt".to_owned())])
        );
        assert_eq!(changes.deleted, HashSet::from(["d.rs".to_owned()]));
    }
}
