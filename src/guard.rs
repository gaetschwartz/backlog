use std::borrow::Cow;
use std::fmt;
use std::sync::LazyLock;

use camino::{Utf8Component, Utf8Path, Utf8PathBuf};
use regex::Regex;

use crate::dir::ENTRY_EXTENSION;

macro_rules! named_enum {
    ($(#[$meta:meta])* $vis:vis enum $name:ident { $($variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        $vis enum $name {
            $($variant),+
        }

        #[allow(dead_code)]
        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }

            pub fn parse(text: &str) -> Option<Self> {
                match text {
                    $($text => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

pub(crate) use named_enum;

pub mod backlogs;
pub mod powershell;

use backlogs::Backlogs;

pub const PROGRAM_NAME: &str = "backlog";
const LEGACY_RUNNER: &str = "just";
const GLOB_CHARS: [char; 4] = ['*', '?', '[', '{'];

const TOKEN_PATTERN: &str = r#"((?:[^\s"\x27]|"[^"]*"|\x27[^\x27]*\x27)+)"#;
const SEGMENT_SEPARATOR_PATTERN: &str = r"&&|\|\||;|\||\n";
const REDIRECT_PATTERN: &str = r"^(?:\d*|&)>>?\|?(.*)$";
const IN_PLACE_PATTERN: &str = r"^(-[A-Za-z]*i|--in-place)";
const ASSIGNMENT_PATTERN: &str = r"^\w+=";
const SHELL_COMMAND_FLAG_PATTERN: &str = r"^-[A-Za-z]*c$";
const INTERPRETER_CODE_FLAG_PATTERN: &str = r"^(?:-[A-Za-z]*[ce]|--eval)$";
const SHELL_CONTROL_PATTERN: &str = r"[;&|<>`\n\\]|\$\(";
const QUOTED_PATTERN: &str = r#""[^"]*"|\x27[^\x27]*\x27"#;
const SCRIPT_MUTATION_PATTERN: &str = r#"(?i)(\b(rm|mv|cp|tee|truncate|unlink|dd|install|ln|sed|shred|save|remove|replace|delete|rmtree|system)\b|write|append|rename|copyfile|truncate|unlink|rmsync|shutil|open\([^)]*[\x27"][wax]|>)"#;
const POWERSHELL_LAUNCH_PATTERN: &str = r"(?i)\b(?:powershell|pwsh)(?:\.exe)?\s";

named_enum! {
    pub enum Verb {
        Rm = "rm",
        Mv = "mv",
        Cp = "cp",
        Tee = "tee",
        Truncate = "truncate",
        Unlink = "unlink",
        Shred = "shred",
        Sed = "sed",
        Dd = "dd",
        Install = "install",
        Ln = "ln",
        Patch = "patch",
        Git = "git",
        Find = "find",
        Xargs = "xargs",
        Eval = "eval",
        Sh = "sh",
        Bash = "bash",
        Zsh = "zsh",
        Dash = "dash",
        Ksh = "ksh",
        Nu = "nu",
        Python = "python",
        Python3 = "python3",
        Perl = "perl",
        Ruby = "ruby",
        Node = "node",
        Php = "php",
        Awk = "awk",
        Powershell = "powershell",
        Pwsh = "pwsh",
        Cmd = "cmd",
    }
}

impl Verb {
    pub fn is_mutating(self) -> bool {
        matches!(
            self,
            Self::Rm
                | Self::Mv
                | Self::Cp
                | Self::Tee
                | Self::Truncate
                | Self::Unlink
                | Self::Shred
                | Self::Sed
                | Self::Dd
                | Self::Install
                | Self::Ln
                | Self::Patch
        )
    }

    pub fn is_powershell(self) -> bool {
        matches!(self, Self::Powershell | Self::Pwsh)
    }

    pub fn is_shell(self) -> bool {
        matches!(
            self,
            Self::Sh | Self::Bash | Self::Zsh | Self::Dash | Self::Ksh
        )
    }

    pub fn is_interpreter(self) -> bool {
        matches!(
            self,
            Self::Nu
                | Self::Python
                | Self::Python3
                | Self::Perl
                | Self::Ruby
                | Self::Node
                | Self::Php
                | Self::Awk
        )
    }
}

named_enum! {
    enum LeadingWord {
        Sudo = "sudo",
        Command = "command",
        Exec = "exec",
        Env = "env",
        Nohup = "nohup",
        Time = "time",
        Builtin = "builtin",
    }
}

named_enum! {
    enum FindAction {
        Delete = "-delete",
        Exec = "-exec",
        Execdir = "-execdir",
        Ok = "-ok",
    }
}

named_enum! {
    pub enum GitSubcommand {
        Rm = "rm",
        Mv = "mv",
        Checkout = "checkout",
        Restore = "restore",
    }
}

named_enum! {
    pub enum Effect {
        Writes = "writes",
        Deletes = "deletes",
        Moves = "moves",
        CopiesOnto = "copies onto",
        Creates = "creates",
        Clears = "clears",
        Targets = "is aimed at",
        Piped = "changes the entries piped into it",
        Held = "changes the entry paths held in a variable",
        Drives = "iterates entries while a later command changes them",
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CmdletUse {
    pub command: String,
    pub effect: Effect,
    pub target: Option<String>,
}

impl CmdletUse {
    pub fn new(command: &str, effect: Effect, target: Option<&str>) -> Self {
        Self {
            command: command.to_owned(),
            effect,
            target: target.map(str::to_owned),
        }
    }
}

impl fmt::Display for CmdletUse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.command, self.effect)?;
        match &self.target {
            Some(target) => write!(f, " {target}"),
            None => Ok(()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeniedVerb {
    Command(Verb),
    Git(GitSubcommand),
    InPlace(Verb),
    Script(Verb),
    Redirect,
    InterpreterScript,
    Cmdlet(CmdletUse),
    EncodedCommand,
}

impl fmt::Display for DeniedVerb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Command(verb) => write!(f, "{verb}"),
            Self::Git(subcommand) => write!(f, "{} {subcommand}", Verb::Git),
            Self::InPlace(verb) => write!(f, "{verb} -i"),
            Self::Script(verb) => write!(f, "{verb} script"),
            Self::Redirect => f.write_str("a redirect into an entry file"),
            Self::InterpreterScript => f.write_str("interpreter script"),
            Self::Cmdlet(usage) => write!(f, "{usage}"),
            Self::EncodedCommand => f.write_str("encoded PowerShell command"),
        }
    }
}

named_enum! {
    pub enum ResealSubcommand {
        Edit = "edit",
        Migrate = "migrate",
    }
}

const ADOPT_FLAG: &str = "--adopt";
const DRY_RUN_FLAG: &str = "--dry-run";
const REVISION_SEPARATOR: &str = "--";
const CURRENT_REVISION: &str = "HEAD";
const MSYS_CMD_FLAGS: [&str; 4] = ["/c", "/k", "//c", "//k"];
const SOURCE_OPTION_PREFIX: &str = "--source=";
const SOURCE_OPTIONS: [&str; 2] = ["--source", "-s"];
const EXECUTABLE_SUFFIX: &str = ".exe";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reseal {
    Adopt,
    Migrate,
}

impl Reseal {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Adopt => {
                "backlog edit <id> --adopt re-seals a hand-edited entry; only the user approves this"
            }
            Self::Migrate => {
                "backlog migrate re-seals every entry it upgrades; only the user approves this"
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    Deny(DeniedVerb),
    Ask(Reseal),
}

impl Verdict {
    pub fn or(self, other: Self) -> Self {
        match (&self, &other) {
            (Self::Deny(_), _) => self,
            (_, Self::Deny(_)) => other,
            (Self::Ask(_), _) => self,
            (Self::Allow, _) => other,
        }
    }

    pub fn denied_verb(self) -> Option<DeniedVerb> {
        match self {
            Self::Deny(verb) => Some(verb),
            Self::Allow | Self::Ask(_) => None,
        }
    }
}

fn compile(pattern: &str) -> Regex {
    Regex::new(pattern).expect("every pattern in this module is a valid regex")
}

fn alternation(verbs: impl Iterator<Item = Verb>) -> String {
    verbs.map(Verb::as_str).collect::<Vec<_>>().join("|")
}

static TOKEN: LazyLock<Regex> = LazyLock::new(|| compile(TOKEN_PATTERN));
static SEGMENT_SEPARATOR: LazyLock<Regex> = LazyLock::new(|| compile(SEGMENT_SEPARATOR_PATTERN));
static REDIRECT: LazyLock<Regex> = LazyLock::new(|| compile(REDIRECT_PATTERN));
static IN_PLACE: LazyLock<Regex> = LazyLock::new(|| compile(IN_PLACE_PATTERN));
static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| compile(ASSIGNMENT_PATTERN));
static SHELL_COMMAND_FLAG: LazyLock<Regex> = LazyLock::new(|| compile(SHELL_COMMAND_FLAG_PATTERN));
static INTERPRETER_CODE_FLAG: LazyLock<Regex> =
    LazyLock::new(|| compile(INTERPRETER_CODE_FLAG_PATTERN));
static SHELL_CONTROL: LazyLock<Regex> = LazyLock::new(|| compile(SHELL_CONTROL_PATTERN));
static QUOTED: LazyLock<Regex> = LazyLock::new(|| compile(QUOTED_PATTERN));
static SCRIPT_MUTATION: LazyLock<Regex> = LazyLock::new(|| compile(SCRIPT_MUTATION_PATTERN));
static POWERSHELL_LAUNCH: LazyLock<Regex> = LazyLock::new(|| compile(POWERSHELL_LAUNCH_PATTERN));
static WRAPPED_SHELL: LazyLock<Regex> = LazyLock::new(|| {
    let shells = alternation(Verb::ALL.iter().copied().filter(|verb| verb.is_shell()));
    compile(&format!(
        r#"\b(?:{shells})\s+-[A-Za-z]*c\s+(?:"((?:[^"\\]|\\.)*)"|\x27([^\x27]*)\x27)"#
    ))
});
static WRAPPED_INTERPRETER: LazyLock<Regex> = LazyLock::new(|| {
    let interpreters = alternation(
        Verb::ALL
            .iter()
            .copied()
            .filter(|verb| verb.is_interpreter()),
    );
    compile(&format!(r"\b(?:{interpreters})\s+-[A-Za-z]*[ce]\b"))
});
static BACKLOG_RECIPE: LazyLock<Regex> = LazyLock::new(|| {
    compile(&format!(
        r"^\s*(?:\w+=\S*\s+)*(?:{LEGACY_RUNNER}\s+)?{PROGRAM_NAME}\s+[a-z][a-z-]*(?:\s|$)"
    ))
});

fn has_glob_chars(text: &str) -> bool {
    text.contains(GLOB_CHARS)
}

fn lexical_absolute(path: &Utf8Path) -> Utf8PathBuf {
    let mut out = Utf8PathBuf::with_capacity(path.as_str().len());
    for component in path.components() {
        match component {
            Utf8Component::Prefix(_) | Utf8Component::RootDir | Utf8Component::Normal(_) => {
                out.push(component.as_str());
            }
            Utf8Component::CurDir => {}
            Utf8Component::ParentDir => {
                if out.as_str().is_empty() {
                    out.push(component.as_str());
                } else if out.parent().is_some() {
                    out.pop();
                }
            }
        }
    }
    out
}

fn resolve_existing(path: Utf8PathBuf) -> Utf8PathBuf {
    let mut missing_tail: Vec<&str> = Vec::new();
    let mut current = path.as_path();
    loop {
        if current.exists() {
            let mut resolved =
                crate::dir::canonicalize(current).unwrap_or_else(|_| current.to_path_buf());
            resolved.extend(missing_tail.iter().rev());
            return resolved;
        }
        match (current.parent(), current.file_name()) {
            (Some(parent), Some(name)) => {
                missing_tail.push(name);
                current = parent;
            }
            _ => return path,
        }
    }
}

fn msys_drive_path(token: &str) -> Option<String> {
    let rest = token.strip_prefix('/')?;
    let mut chars = rest.chars();
    let letter = chars.next().filter(char::is_ascii_alphabetic)?;
    let tail = chars.as_str();
    if tail.is_empty() {
        Some(format!("{}:/", letter.to_ascii_uppercase()))
    } else {
        tail.starts_with('/')
            .then(|| format!("{}:{tail}", letter.to_ascii_uppercase()))
    }
}

pub fn real_path(cwd: &Utf8Path, token: &str) -> Utf8PathBuf {
    let drive_form = if cfg!(windows) {
        msys_drive_path(token)
    } else {
        None
    };
    let token_path = Utf8Path::new(drive_form.as_deref().unwrap_or(token));
    let joined: Cow<'_, Utf8Path> = if token_path.is_absolute() {
        Cow::Borrowed(token_path)
    } else {
        Cow::Owned(cwd.join(token_path))
    };
    let mut normalised = lexical_absolute(&joined);
    if !normalised.is_absolute()
        && let Some(process_dir) = std::env::current_dir()
            .ok()
            .and_then(|path| Utf8PathBuf::try_from(path).ok())
    {
        normalised = lexical_absolute(&process_dir.join(&normalised));
    }
    resolve_existing(normalised)
}

fn is_entry_id(stem: &str) -> bool {
    let mut chars = stem.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphanumeric() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub fn is_entry_name(name: &str) -> bool {
    name.strip_suffix(ENTRY_EXTENSION)
        .and_then(|stem| stem.strip_suffix('.'))
        .is_some_and(is_entry_id)
}

fn entry_shaped(name: &str) -> bool {
    is_entry_name(name) || has_glob_chars(name)
}

fn targets_entry(backlogs: &Backlogs, cwd: &Utf8Path, token: &str) -> bool {
    if token.is_empty() || token.starts_with('-') || token.contains('$') {
        return false;
    }
    backlogs.targets(&real_path(cwd, token))
}

fn program_name(word: &str) -> String {
    let name = Utf8Path::new(word.trim_start_matches('\\'))
        .file_name()
        .unwrap_or("")
        .to_lowercase();
    match name.strip_suffix(EXECUTABLE_SUFFIX) {
        Some(stem) => stem.to_owned(),
        None => name,
    }
}

fn reseal_of(words: &[Cow<'_, str>]) -> Option<Reseal> {
    let (first, rest) = words.split_first()?;
    let mut program = program_name(first);
    let mut rest = rest;
    if program == LEGACY_RUNNER {
        let (runner_target, tail) = rest.split_first()?;
        program = program_name(runner_target);
        rest = tail;
    }
    if program != PROGRAM_NAME {
        return None;
    }
    let subcommand = rest.iter().find(|arg| !arg.starts_with('-'))?;
    match ResealSubcommand::parse(subcommand)? {
        ResealSubcommand::Edit => rest
            .iter()
            .any(|arg| arg == ADOPT_FLAG)
            .then_some(Reseal::Adopt),
        ResealSubcommand::Migrate => rest
            .iter()
            .all(|arg| arg != DRY_RUN_FLAG)
            .then_some(Reseal::Migrate),
    }
}

fn strip_quote_chars(token: &str) -> Cow<'_, str> {
    if token.contains(['"', '\'']) {
        Cow::Owned(token.chars().filter(|c| !matches!(c, '"' | '\'')).collect())
    } else {
        Cow::Borrowed(token)
    }
}

fn tokens(segment: &str) -> Vec<Cow<'_, str>> {
    TOKEN
        .find_iter(segment)
        .map(|found| strip_quote_chars(found.as_str()))
        .collect()
}

fn strip_prefix<'w, 'a>(words: &'w [Cow<'a, str>]) -> &'w [Cow<'a, str>] {
    let mut rest = words;
    while let Some(first) = rest.first() {
        let leading = LeadingWord::parse(first.trim_start_matches('\\'));
        if leading.is_none() && !ASSIGNMENT.is_match(first) {
            break;
        }
        rest = &rest[1..];
        if matches!(leading, Some(LeadingWord::Sudo | LeadingWord::Env)) {
            while rest.first().is_some_and(|word| word.starts_with('-')) {
                rest = &rest[1..];
            }
        }
    }
    rest
}

fn redirect_targets<'w>(words: &'w [Cow<'_, str>]) -> impl Iterator<Item = &'w str> {
    words
        .iter()
        .enumerate()
        .filter_map(move |(index, word)| {
            let text: &'w str = word;
            let captures = REDIRECT.captures(text)?;
            let target = captures.get(1).map_or("", |found| found.as_str());
            Some(if target.is_empty() {
                words.get(index + 1).map_or("", |next| &**next)
            } else {
                target
            })
        })
        .filter(|target| !target.starts_with('&'))
}

fn join_words(words: &[Cow<'_, str>]) -> String {
    words
        .iter()
        .map(|word| &**word)
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) struct Scan<'a> {
    pub(crate) backlogs: &'a Backlogs,
    pub(crate) cwd: &'a Utf8Path,
    pub(crate) whole: &'a str,
}

impl Scan<'_> {
    fn targets_entry(&self, token: &str) -> bool {
        targets_entry(self.backlogs, self.cwd, token)
    }

    fn any_target(&self, args: &[Cow<'_, str>]) -> bool {
        args.iter().any(|arg| self.targets_entry(arg))
    }

    fn last_operand_targets(&self, args: &[Cow<'_, str>]) -> bool {
        args.iter()
            .rfind(|arg| !arg.starts_with('-'))
            .is_some_and(|operand| self.targets_entry(operand))
    }

    fn restores_a_revision(&self, args: &[Cow<'_, str>]) -> bool {
        let Some(separator) = args.iter().position(|arg| arg == REVISION_SEPARATOR) else {
            return false;
        };
        let revision_given = args
            .iter()
            .take(separator)
            .any(|arg| !arg.starts_with('-') && arg != CURRENT_REVISION);
        revision_given && self.any_target(args.get(separator + 1..).unwrap_or(&[]))
    }

    fn restores_from_a_source(&self, args: &[Cow<'_, str>]) -> bool {
        let source = args
            .iter()
            .enumerate()
            .filter_map(|(at, arg)| {
                if let Some(value) = arg.strip_prefix(SOURCE_OPTION_PREFIX) {
                    Some(value)
                } else if SOURCE_OPTIONS.contains(&&**arg) {
                    args.get(at + 1).map(|value| &**value)
                } else {
                    None
                }
            })
            .next_back();
        source.is_some_and(|revision| revision != CURRENT_REVISION) && self.any_target(args)
    }

    fn deny_if(hit: bool, verb: DeniedVerb) -> Verdict {
        if hit {
            Verdict::Deny(verb)
        } else {
            Verdict::Allow
        }
    }

    pub(crate) fn verdict_for(&self, verb: Verb, args: &[Cow<'_, str>]) -> Verdict {
        match verb {
            Verb::Rm | Verb::Mv | Verb::Tee | Verb::Truncate | Verb::Unlink | Verb::Shred => {
                Self::deny_if(self.any_target(args), DeniedVerb::Command(verb))
            }
            Verb::Git => {
                let Some((at, subcommand)) = args
                    .iter()
                    .position(|arg| !arg.starts_with('-'))
                    .and_then(|at| {
                        let subcommand = GitSubcommand::parse(args.get(at)?)?;
                        Some((at, subcommand))
                    })
                else {
                    return Verdict::Allow;
                };
                let hit = match subcommand {
                    GitSubcommand::Rm | GitSubcommand::Mv => self.any_target(args),
                    GitSubcommand::Checkout => {
                        self.restores_a_revision(args.get(at + 1..).unwrap_or(&[]))
                    }
                    GitSubcommand::Restore => {
                        self.restores_from_a_source(args.get(at + 1..).unwrap_or(&[]))
                    }
                };
                Self::deny_if(hit, DeniedVerb::Git(subcommand))
            }
            Verb::Patch => Self::deny_if(
                self.any_target(args) || self.backlogs.is_dir(self.cwd),
                DeniedVerb::Command(verb),
            ),
            Verb::Cp | Verb::Install | Verb::Ln => {
                Self::deny_if(self.last_operand_targets(args), DeniedVerb::Command(verb))
            }
            Verb::Dd => Self::deny_if(
                args.iter().any(|arg| {
                    arg.strip_prefix("of=")
                        .is_some_and(|output| self.targets_entry(output))
                }),
                DeniedVerb::Command(verb),
            ),
            Verb::Sed | Verb::Perl => Self::deny_if(
                args.iter().any(|arg| IN_PLACE.is_match(arg)) && self.any_target(args),
                DeniedVerb::InPlace(verb),
            ),
            Verb::Find => Self::deny_if(
                self.any_target(args) && args.iter().any(|arg| FindAction::parse(arg).is_some()),
                DeniedVerb::Command(verb),
            ),
            Verb::Xargs => Self::deny_if(
                args.iter()
                    .any(|arg| Verb::parse(arg).is_some_and(Verb::is_mutating))
                    && self.backlogs.mentioned_in(self.whole),
                DeniedVerb::Command(verb),
            ),
            Verb::Eval => classify_bash(&join_words(args), self.cwd, self.backlogs),
            Verb::Sh | Verb::Bash | Verb::Zsh | Verb::Dash | Verb::Ksh => {
                let Some(flag_at) = args.iter().position(|arg| SHELL_COMMAND_FLAG.is_match(arg))
                else {
                    return Verdict::Allow;
                };
                let inner = args.get(flag_at + 1).map_or("", |word| &**word);
                classify_bash(inner, self.cwd, self.backlogs)
            }
            Verb::Powershell | Verb::Pwsh => {
                powershell::invocation_verdict(args, self.cwd, self.backlogs)
            }
            Verb::Cmd => {
                let Some(flag_at) = args.iter().position(|arg| {
                    MSYS_CMD_FLAGS
                        .iter()
                        .any(|flag| arg.eq_ignore_ascii_case(flag))
                }) else {
                    return Verdict::Allow;
                };
                let inner = args
                    .iter()
                    .skip(flag_at + 1)
                    .map(|word| &**word)
                    .collect::<Vec<_>>()
                    .join(" ");
                powershell::classify(&inner, self.cwd, self.backlogs)
            }
            Verb::Nu
            | Verb::Python
            | Verb::Python3
            | Verb::Ruby
            | Verb::Node
            | Verb::Php
            | Verb::Awk => {
                if !args.iter().any(|arg| INTERPRETER_CODE_FLAG.is_match(arg)) {
                    return Verdict::Allow;
                }
                let code = join_words(args);
                Self::deny_if(
                    self.backlogs.mentioned_in(&code) && SCRIPT_MUTATION.is_match(&code),
                    DeniedVerb::Script(verb),
                )
            }
        }
    }

    fn segment_verdict(&self, words: &[Cow<'_, str>]) -> Verdict {
        if redirect_targets(words).any(|target| self.targets_entry(target)) {
            return Verdict::Deny(DeniedVerb::Redirect);
        }
        let command = strip_prefix(words);
        let reseal = reseal_of(command).map_or(Verdict::Allow, Verdict::Ask);
        let by_verb = command
            .first()
            .map(|first| program_name(first))
            .and_then(|name| Verb::parse(&name))
            .map_or(Verdict::Allow, |verb| {
                self.verdict_for(verb, command.get(1..).unwrap_or(&[]))
            });
        by_verb.or(reseal)
    }
}

struct Variable {
    name: String,
    braced: String,
    bare: String,
    value: String,
}

impl Variable {
    fn new(name: &str, value: &str) -> Self {
        Self {
            name: name.to_owned(),
            braced: format!("${{{name}}}"),
            bare: format!("${name}"),
            value: value.to_owned(),
        }
    }
}

fn assign(variables: &mut Vec<Variable>, name: &str, value: &str) {
    match variables.iter_mut().find(|variable| variable.name == name) {
        Some(existing) => value.clone_into(&mut existing.value),
        None => variables.push(Variable::new(name, value)),
    }
}

fn expand_vars<'a>(word: Cow<'a, str>, variables: &[Variable]) -> Cow<'a, str> {
    variables.iter().fold(word, |mut current, variable| {
        for needle in [&variable.braced, &variable.bare] {
            if current.contains(needle.as_str()) {
                current = Cow::Owned(current.replace(needle.as_str(), &variable.value));
            }
        }
        current
    })
}

fn whole_command_verdict(command: &str, cwd: &Utf8Path, backlogs: &Backlogs) -> Verdict {
    let wrapped = WRAPPED_SHELL
        .captures_iter(command)
        .map(|captures| {
            let inner = captures
                .get(1)
                .or_else(|| captures.get(2))
                .map_or("", |found| found.as_str());
            classify_bash(inner, cwd, backlogs)
        })
        .fold(Verdict::Allow, Verdict::or);
    let launched = POWERSHELL_LAUNCH
        .find_iter(command)
        .map(|found| {
            powershell::wrapped_invocation_verdict(
                command.get(found.end()..).unwrap_or(""),
                cwd,
                backlogs,
            )
        })
        .fold(Verdict::Allow, Verdict::or);
    let scripted = if WRAPPED_INTERPRETER.is_match(command)
        && backlogs.mentioned_in(command)
        && SCRIPT_MUTATION.is_match(command)
    {
        Verdict::Deny(DeniedVerb::InterpreterScript)
    } else {
        Verdict::Allow
    };
    wrapped.or(launched).or(scripted)
}

fn is_backlog_recipe(command: &str) -> bool {
    BACKLOG_RECIPE.is_match(command)
        && !SHELL_CONTROL.is_match(&QUOTED.replace_all(command, ""))
        && !command.contains('`')
        && !command.contains("$(")
}

pub fn classify_bash(command: &str, cwd: &Utf8Path, backlogs: &Backlogs) -> Verdict {
    if is_backlog_recipe(command) {
        return reseal_of(strip_prefix(&tokens(command))).map_or(Verdict::Allow, Verdict::Ask);
    }
    let whole = whole_command_verdict(command, cwd, backlogs);
    if matches!(whole, Verdict::Deny(_)) {
        return whole;
    }
    let mut where_now = cwd.to_path_buf();
    let mut variables: Vec<Variable> = Vec::new();
    let mut verdict = whole;
    let normalised = if command.contains(">|") {
        Cow::Owned(command.replace(">|", ">"))
    } else {
        Cow::Borrowed(command)
    };
    for segment in SEGMENT_SEPARATOR.split(&normalised) {
        let words: Vec<Cow<'_, str>> = tokens(segment)
            .into_iter()
            .map(|word| expand_vars(word, &variables))
            .collect();
        if words.is_empty() {
            continue;
        }
        if words.iter().all(|word| ASSIGNMENT.is_match(word)) {
            for word in &words {
                let (name, value) = word.split_once('=').unwrap_or((word, ""));
                assign(&mut variables, name, value);
            }
            continue;
        }
        let stripped = strip_prefix(&words);
        if stripped.len() > 1 && stripped.first().is_some_and(|word| &**word == "cd") {
            if let Some(target) = stripped.get(1) {
                where_now = real_path(&where_now, target);
            }
            continue;
        }
        let scan = Scan {
            backlogs,
            cwd: &where_now,
            whole: command,
        };
        verdict = verdict.or(scan.segment_verdict(&words));
        if matches!(verdict, Verdict::Deny(_)) {
            return verdict;
        }
    }
    verdict
}

fn glob_may_match(glob: &str, dir_relative: &str) -> bool {
    let segments: Vec<&str> = glob
        .split('/')
        .filter(|segment| !segment.is_empty() && *segment != ".")
        .collect();
    let Some((&last, parents)) = segments.split_last() else {
        return true;
    };
    if !has_glob_chars(glob) {
        return parents.join("/") == dir_relative && is_entry_name(last);
    }
    let literal: Vec<&str> = segments
        .iter()
        .copied()
        .take_while(|segment| !has_glob_chars(segment))
        .collect();
    let dir_parts: Vec<&str> = dir_relative.split('/').collect();
    let shared = literal.len().min(dir_parts.len());
    if literal[..shared] != dir_parts[..shared] {
        return false;
    }
    let extension = last
        .rsplit_once('.')
        .map(|(_, extension)| extension)
        .filter(|extension| {
            !extension.is_empty() && extension.chars().all(|c| c.is_ascii_alphanumeric())
        });
    extension.is_none_or(|extension| extension == ENTRY_EXTENSION)
}

fn slash_separated(path: &Utf8Path) -> String {
    path.as_str().replace(std::path::MAIN_SEPARATOR, "/")
}

fn relative_remainder(path: &Utf8Path, base: &Utf8Path) -> Option<String> {
    path.strip_prefix(base).ok().map(slash_separated)
}

pub fn scope_includes_entries(
    cwd: &Utf8Path,
    dir: &Utf8Path,
    relative_path: &str,
    include_glob: &str,
) -> bool {
    let scope = real_path(
        cwd,
        if relative_path.is_empty() {
            "."
        } else {
            relative_path
        },
    );
    if Backlogs::at(dir).is_entry(&scope) {
        return true;
    }
    let Some(from_scope) = relative_remainder(dir, &scope) else {
        return false;
    };
    if include_glob.is_empty() {
        return true;
    }
    let dir_relative = match dir.strip_prefix(cwd) {
        Ok(rest) if !rest.as_str().is_empty() => slash_separated(rest),
        _ => from_scope,
    };
    glob_may_match(include_glob, &dir_relative)
}
