#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    X86_64LinuxGnu,
    Aarch64LinuxGnu,
    X86_64LinuxMusl,
    Aarch64LinuxMusl,
    X86_64Apple,
    Aarch64Apple,
    X86_64WindowsMsvc,
}

pub const COMPILED_TRIPLE: &str = env!("BACKLOG_TARGET");
const ASSET_PREFIX: &str = "backlog-";
const WINDOWS_SUFFIX: &str = ".exe";

impl Target {
    pub const ALL: [Self; 7] = [
        Self::X86_64LinuxGnu,
        Self::Aarch64LinuxGnu,
        Self::X86_64LinuxMusl,
        Self::Aarch64LinuxMusl,
        Self::X86_64Apple,
        Self::Aarch64Apple,
        Self::X86_64WindowsMsvc,
    ];

    pub const fn triple(self) -> &'static str {
        match self {
            Self::X86_64LinuxGnu => "x86_64-unknown-linux-gnu",
            Self::Aarch64LinuxGnu => "aarch64-unknown-linux-gnu",
            Self::X86_64LinuxMusl => "x86_64-unknown-linux-musl",
            Self::Aarch64LinuxMusl => "aarch64-unknown-linux-musl",
            Self::X86_64Apple => "x86_64-apple-darwin",
            Self::Aarch64Apple => "aarch64-apple-darwin",
            Self::X86_64WindowsMsvc => "x86_64-pc-windows-msvc",
        }
    }

    pub fn from_triple(triple: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|target| target.triple() == triple)
    }

    pub fn compiled() -> Option<Self> {
        Self::from_triple(COMPILED_TRIPLE)
    }

    pub const fn is_windows(self) -> bool {
        matches!(self, Self::X86_64WindowsMsvc)
    }

    pub fn asset_name(self) -> String {
        let suffix = if self.is_windows() {
            WINDOWS_SUFFIX
        } else {
            ""
        };
        format!("{ASSET_PREFIX}{}{suffix}", self.triple())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_target_round_trips_through_its_triple() {
        for target in Target::ALL {
            assert_eq!(Target::from_triple(target.triple()), Some(target));
        }
    }

    #[test]
    fn asset_names_follow_the_release_naming() {
        assert_eq!(
            Target::X86_64LinuxMusl.asset_name(),
            "backlog-x86_64-unknown-linux-musl"
        );
        assert_eq!(
            Target::X86_64WindowsMsvc.asset_name(),
            "backlog-x86_64-pc-windows-msvc.exe"
        );
    }
}
