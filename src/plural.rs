pub fn entries(count: usize) -> String {
    if count == 1 {
        "1 entry".to_owned()
    } else {
        format!("{count} entries")
    }
}

pub const fn fail(count: usize) -> &'static str {
    if count == 1 {
        "fails its"
    } else {
        "fail their"
    }
}
