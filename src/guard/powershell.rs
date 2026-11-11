use std::borrow::Cow;

use camino::{Utf8Path, Utf8PathBuf};

use super::backlogs::Backlogs;
use super::{DeniedVerb, Scan, Verb, Verdict, entry_shaped, program_name, real_path, reseal_of};

named_enum! {
    enum ReadOnlyCommand {
        GetContent = "get-content",
        Gc = "gc",
        Cat = "cat",
        Type = "type",
        GetChildItem = "get-childitem",
        Ls = "ls",
        Dir = "dir",
        Gci = "gci",
        SelectString = "select-string",
        Sls = "sls",
        TestPath = "test-path",
        GetItem = "get-item",
        Gi = "gi",
        GetItemProperty = "get-itemproperty",
        ResolvePath = "resolve-path",
        GetFileHash = "get-filehash",
        SplitPath = "split-path",
        JoinPath = "join-path",
        GetLocation = "get-location",
        WriteHost = "write-host",
        WriteOutput = "write-output",
        Echo = "echo",
        Rg = "rg",
        Fd = "fd",
        Findstr = "findstr",
        Head = "head",
        Tail = "tail",
        Wc = "wc",
        Bat = "bat",
        More = "more",
        Less = "less",
        Diff = "diff",
        Fc = "fc",
    }
}

named_enum! {
    enum MutatingCommand {
        RemoveItem = "remove-item",
        Ri = "ri",
        Rm = "rm",
        Rmdir = "rmdir",
        Rd = "rd",
        Del = "del",
        Erase = "erase",
        MoveItem = "move-item",
        Mi = "mi",
        Mv = "mv",
        Move = "move",
        CopyItem = "copy-item",
        Cpi = "cpi",
        Cp = "cp",
        Copy = "copy",
        RenameItem = "rename-item",
        Rni = "rni",
        Ren = "ren",
        SetContent = "set-content",
        Sc = "sc",
        AddContent = "add-content",
        Ac = "ac",
        ClearContent = "clear-content",
        Clc = "clc",
        OutFile = "out-file",
        NewItem = "new-item",
        Ni = "ni",
        Mkdir = "mkdir",
        Md = "md",
        SetItem = "set-item",
        Si = "si",
        SetItemProperty = "set-itemproperty",
        Sp = "sp",
        TeeObject = "tee-object",
        Tee = "tee",
        ExportCsv = "export-csv",
        ExportClixml = "export-clixml",
        InvokeWebRequest = "invoke-webrequest",
        Iwr = "iwr",
        Curl = "curl",
        Wget = "wget",
    }
}

named_enum! {
    enum ContentSink {
        SetContent = "set-content",
        Sc = "sc",
        AddContent = "add-content",
        Ac = "ac",
        OutFile = "out-file",
        TeeObject = "tee-object",
        Tee = "tee",
        ExportCsv = "export-csv",
        ExportClixml = "export-clixml",
    }
}

named_enum! {
    enum ScriptCommand {
        ForEachObject = "foreach-object",
        Percent = "%",
        Foreach = "foreach",
    }
}

named_enum! {
    enum ExecutingCommand {
        InvokeExpression = "invoke-expression",
        Iex = "iex",
        InvokeCommand = "invoke-command",
        Icm = "icm",
        StartProcess = "start-process",
        Saps = "saps",
        Start = "start",
    }
}

named_enum! {
    enum DirectoryChange {
        Cd = "cd",
        Chdir = "chdir",
        SetLocation = "set-location",
        Sl = "sl",
        PushLocation = "push-location",
        Pushd = "pushd",
    }
}

named_enum! {
    enum InvocationFlag {
        Command = "command",
        EncodedCommand = "encodedcommand",
    }
}

const CALL_OPERATOR: &str = "&";
const ENCODED_COMMAND_ALIAS: &str = "ec";
const REDIRECT_SINK: &str = "$null";

#[derive(Clone, Debug, Default)]
struct Word {
    segments: Vec<(String, bool)>,
}

impl Word {
    fn push(&mut self, text: &str, expandable: bool) {
        match self.segments.last_mut() {
            Some((last, last_expandable)) if *last_expandable == expandable => last.push_str(text),
            _ => self.segments.push((text.to_owned(), expandable)),
        }
    }

    fn raw(&self) -> String {
        self.segments
            .iter()
            .map(|(text, _)| text.as_str())
            .collect()
    }

    fn resolve(&self, variables: &Variables) -> Resolved {
        let mut text = String::new();
        let mut unresolved = false;
        for (segment, expandable) in &self.segments {
            if *expandable {
                unresolved |= variables.expand_into(segment, &mut text);
            } else {
                text.push_str(segment);
            }
        }
        Resolved { text, unresolved }
    }

    fn split_assignment(&self) -> Option<(String, Word)> {
        let mut name = String::new();
        for (index, (segment, expandable)) in self.segments.iter().enumerate() {
            if !*expandable {
                name.push_str(segment);
                continue;
            }
            if let Some((before, after)) = segment.split_once('=') {
                name.push_str(before);
                let mut value = Word::default();
                value.push(after, true);
                for (rest, rest_expandable) in self.segments.iter().skip(index + 1) {
                    value.push(rest, *rest_expandable);
                }
                return Some((name, value));
            }
            name.push_str(segment);
        }
        None
    }
}

struct Resolved {
    text: String,
    unresolved: bool,
}

impl Resolved {
    fn candidate(&self) -> Option<Cow<'_, str>> {
        let text = self.text.trim();
        if text.is_empty() {
            return None;
        }
        let value = if let Some(flag) = text.strip_prefix('-') {
            flag.split_once(':').map(|(_, value)| value)?
        } else {
            text
        };
        (!value.is_empty()).then(|| Cow::Owned(value.replace('\\', "/")))
    }

    fn entry_fragment(&self) -> bool {
        if !self.unresolved {
            return false;
        }
        let normalised = self.text.replace('\\', "/");
        let fragment = normalised.rsplit('/').next().unwrap_or("");
        !fragment.contains('$') && entry_shaped(fragment)
    }
}

struct Variables {
    entries: Vec<(String, String)>,
}

impl Variables {
    fn seeded(cwd: &Utf8Path) -> Self {
        Self {
            entries: vec![("pwd".to_owned(), cwd.as_str().to_owned())],
        }
    }

    fn set(&mut self, name: &str, value: Option<String>) {
        let key = name.trim().trim_start_matches('$').to_lowercase();
        let key = key.trim_matches(['{', '}']).to_owned();
        self.entries.retain(|(known, _)| *known != key);
        if let Some(value) = value {
            self.entries.push((key, value));
        }
    }

    fn lookup(&self, name: &str) -> Option<&str> {
        let key = name.to_lowercase();
        self.entries
            .iter()
            .find(|(known, _)| *known == key)
            .map(|(_, value)| value.as_str())
    }

    fn expand_into(&self, segment: &str, out: &mut String) -> bool {
        let chars: Vec<char> = segment.chars().collect();
        let mut unresolved = false;
        let mut index = 0;
        while let Some(&c) = chars.get(index) {
            if c != '$' {
                out.push(c);
                index += 1;
                continue;
            }
            let (name, end) = variable_name(&chars, index + 1);
            match name {
                None => {
                    out.push('$');
                    index += 1;
                }
                Some(name) => {
                    match self.lookup(&name) {
                        Some(value) => out.push_str(value),
                        None => {
                            unresolved = true;
                            out.extend(chars.iter().skip(index).take(end - index));
                        }
                    }
                    index = end;
                }
            }
        }
        unresolved
    }
}

fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn variable_name(chars: &[char], from: usize) -> (Option<String>, usize) {
    match chars.get(from) {
        Some('{') => {
            let close = chars
                .iter()
                .skip(from)
                .position(|&c| c == '}')
                .map(|offset| from + offset);
            match close {
                Some(close) => (
                    Some(chars.iter().skip(from + 1).take(close - from - 1).collect()),
                    close + 1,
                ),
                None => (None, from),
            }
        }
        Some(&c) if is_name_start(c) => {
            let mut end = from;
            while chars
                .get(end)
                .is_some_and(|&c| c.is_ascii_alphanumeric() || c == '_')
            {
                end += 1;
            }
            if chars.get(end) == Some(&':') && chars.get(end + 1).is_some_and(|&c| is_name_start(c))
            {
                end += 1;
                while chars
                    .get(end)
                    .is_some_and(|&c| c.is_ascii_alphanumeric() || c == '_')
                {
                    end += 1;
                }
            }
            (
                Some(chars.iter().skip(from).take(end - from).collect()),
                end,
            )
        }
        _ => (None, from),
    }
}

#[derive(Debug, Default)]
struct Statement {
    words: Vec<Word>,
    redirects: Vec<Word>,
    piped: bool,
}

struct Lexer {
    chars: Vec<char>,
    pos: usize,
    statements: Vec<Statement>,
    current: Statement,
    word: Word,
    started: bool,
    redirect_pending: bool,
}

impl Lexer {
    fn peek(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos + offset).copied()
    }

    fn end_word(&mut self) {
        if !self.started {
            return;
        }
        let word = std::mem::take(&mut self.word);
        self.started = false;
        if self.redirect_pending {
            self.redirect_pending = false;
            self.current.redirects.push(word);
        } else {
            self.current.words.push(word);
        }
    }

    fn end_statement(&mut self, piped_next: bool) {
        self.end_word();
        self.redirect_pending = false;
        let finished = std::mem::replace(
            &mut self.current,
            Statement {
                piped: piped_next,
                ..Statement::default()
            },
        );
        if !finished.words.is_empty() || !finished.redirects.is_empty() {
            self.statements.push(finished);
        } else if finished.piped {
            self.current.piped = true;
        }
    }

    fn push_char(&mut self, c: char, expandable: bool) {
        self.word.push(c.encode_utf8(&mut [0; 4]), expandable);
        self.started = true;
    }

    fn skip_to_line_end(&mut self) {
        while self.peek(0).is_some_and(|c| c != '\n') {
            self.pos += 1;
        }
    }

    fn single_quoted(&mut self) {
        self.pos += 1;
        self.started = true;
        let mut text = String::new();
        while let Some(c) = self.peek(0) {
            self.pos += 1;
            if c == '\'' {
                if self.peek(0) == Some('\'') {
                    text.push('\'');
                    self.pos += 1;
                    continue;
                }
                break;
            }
            text.push(c);
        }
        self.word.push(&text, false);
    }

    fn double_quoted(&mut self) {
        self.pos += 1;
        self.started = true;
        while let Some(c) = self.peek(0) {
            self.pos += 1;
            match c {
                '"' => {
                    if self.peek(0) == Some('"') {
                        self.pos += 1;
                        self.word.push("\"", false);
                        continue;
                    }
                    return;
                }
                '`' => {
                    if let Some(escaped) = self.peek(0) {
                        self.pos += 1;
                        self.word.push(escaped.encode_utf8(&mut [0; 4]), false);
                    }
                }
                other => self.word.push(other.encode_utf8(&mut [0; 4]), true),
            }
        }
    }

    fn here_string_quote(&self) -> Option<char> {
        let quote = self.peek(1).filter(|&c| c == '\'' || c == '"')?;
        let mut offset = 2;
        while self
            .peek(offset)
            .is_some_and(|c| c == ' ' || c == '\t' || c == '\r')
        {
            offset += 1;
        }
        (self.peek(offset) == Some('\n')).then_some(quote)
    }

    fn here_string(&mut self, quote: char) {
        self.pos += 2;
        while self.peek(0).is_some_and(|c| c != '\n') {
            self.pos += 1;
        }
        self.pos += 1;
        self.started = true;
        let mut text = String::new();
        while self.pos < self.chars.len() {
            let at_line_start = self.pos == 0 || self.chars.get(self.pos - 1) == Some(&'\n');
            if at_line_start && self.peek(0) == Some(quote) && self.peek(1) == Some('@') {
                self.pos += 2;
                break;
            }
            if let Some(c) = self.peek(0) {
                text.push(c);
            }
            self.pos += 1;
        }
        self.word.push(&text, quote == '"');
    }

    fn redirect(&mut self) {
        let prefix = self.word.raw();
        let is_descriptor = self.started
            && !prefix.is_empty()
            && prefix.chars().all(|c| c.is_ascii_digit() || c == '*');
        if is_descriptor {
            self.word = Word::default();
            self.started = false;
        } else {
            self.end_word();
        }
        while self.peek(0) == Some('>') {
            self.pos += 1;
        }
        if self.peek(0) == Some('&') && self.peek(1).is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 2;
            return;
        }
        self.redirect_pending = true;
    }

    fn run(&mut self) {
        while let Some(c) = self.peek(0) {
            match c {
                '\n' | '\r' => {
                    self.pos += 1;
                    self.end_statement(false);
                }
                ' ' | '\t' | '(' | ')' | ',' => {
                    self.pos += 1;
                    self.end_word();
                }
                '`' => {
                    self.pos += 1;
                    match self.peek(0) {
                        Some('\n') => {
                            self.pos += 1;
                            self.end_word();
                        }
                        Some('\r') if self.peek(1) == Some('\n') => {
                            self.pos += 2;
                            self.end_word();
                        }
                        Some(escaped) => {
                            self.pos += 1;
                            self.push_char(escaped, false);
                        }
                        None => {}
                    }
                }
                '\'' => self.single_quoted(),
                '"' => self.double_quoted(),
                '@' => match self.here_string_quote() {
                    Some(quote) => self.here_string(quote),
                    None if self.peek(1) == Some('(') => {
                        self.pos += 1;
                        self.end_word();
                    }
                    None => {
                        self.pos += 1;
                        self.push_char('@', true);
                    }
                },
                '#' if !self.started => self.skip_to_line_end(),
                '<' if !self.started && self.peek(1) == Some('#') => {
                    self.pos += 2;
                    while self.pos < self.chars.len()
                        && !(self.peek(0) == Some('#') && self.peek(1) == Some('>'))
                    {
                        self.pos += 1;
                    }
                    self.pos += 2;
                }
                ';' | '{' | '}' => {
                    self.pos += 1;
                    self.end_statement(false);
                }
                '|' => {
                    let doubled = self.peek(1) == Some('|');
                    self.pos += if doubled { 2 } else { 1 };
                    self.end_statement(!doubled);
                }
                '&' if self.peek(1) == Some('&') => {
                    self.pos += 2;
                    self.end_statement(false);
                }
                '&' if !self.started => {
                    self.pos += 1;
                    self.push_char('&', false);
                    self.end_word();
                }
                '>' => self.redirect(),
                '$' if self.peek(1) == Some('(') => {
                    self.pos += 2;
                    self.end_word();
                }
                '$' if self.peek(1) == Some('{') => {
                    let close =
                        (self.pos..self.chars.len()).find(|&i| self.chars.get(i) == Some(&'}'));
                    match close {
                        Some(close) => {
                            let text: String = self
                                .chars
                                .iter()
                                .skip(self.pos)
                                .take(close - self.pos + 1)
                                .collect();
                            self.word.push(&text, true);
                            self.started = true;
                            self.pos = close + 1;
                        }
                        None => {
                            self.pos += 1;
                            self.push_char('$', true);
                        }
                    }
                }
                other => {
                    self.pos += 1;
                    self.push_char(other, true);
                }
            }
        }
        self.end_statement(false);
    }
}

fn parse(source: &str) -> Vec<Statement> {
    let mut lexer = Lexer {
        chars: source.chars().collect(),
        pos: 0,
        statements: Vec::new(),
        current: Statement::default(),
        word: Word::default(),
        started: false,
        redirect_pending: false,
    };
    lexer.run();
    lexer.statements
}

fn invocation_flag(argument: &str) -> Option<InvocationFlag> {
    let body = argument
        .strip_prefix('-')
        .or_else(|| argument.strip_prefix('/'))?
        .to_lowercase();
    if body.is_empty() {
        return None;
    }
    if body == ENCODED_COMMAND_ALIAS {
        return Some(InvocationFlag::EncodedCommand);
    }
    InvocationFlag::ALL
        .iter()
        .copied()
        .rev()
        .find(|flag| flag.as_str().starts_with(&body))
}

pub fn invocation_verdict(args: &[Cow<'_, str>], cwd: &Utf8Path, backlogs: &Backlogs) -> Verdict {
    for (index, argument) in args.iter().enumerate() {
        match invocation_flag(argument) {
            Some(InvocationFlag::EncodedCommand) => {
                return if backlogs.is_present() {
                    Verdict::Deny(DeniedVerb::EncodedCommand)
                } else {
                    Verdict::Allow
                };
            }
            Some(InvocationFlag::Command) => {
                let code = args
                    .iter()
                    .skip(index + 1)
                    .map(|word| &**word)
                    .collect::<Vec<_>>()
                    .join(" ");
                return classify(&code, cwd, backlogs);
            }
            None => {}
        }
    }
    Verdict::Allow
}

pub fn wrapped_invocation_verdict(text: &str, cwd: &Utf8Path, backlogs: &Backlogs) -> Verdict {
    let Some(first) = parse(text).into_iter().next() else {
        return Verdict::Allow;
    };
    let variables = Variables::seeded(cwd);
    let args: Vec<Cow<'_, str>> = first
        .words
        .iter()
        .map(|word| Cow::Owned(word.resolve(&variables).text))
        .collect();
    invocation_verdict(&args, cwd, backlogs)
}

struct Walk<'a> {
    cwd: Utf8PathBuf,
    variables: Variables,
    backlogs: &'a Backlogs,
}

impl Walk<'_> {
    fn hits(&self, resolved: &Resolved) -> bool {
        resolved.entry_fragment()
            || resolved.candidate().is_some_and(|candidate| {
                !candidate.contains('$') && self.backlogs.targets(&real_path(&self.cwd, &candidate))
            })
    }

    fn hits_an_entry(&self, resolved: &Resolved) -> bool {
        resolved.entry_fragment()
            || resolved.candidate().is_some_and(|candidate| {
                !candidate.contains('$')
                    && self
                        .backlogs
                        .targets_an_entry(&real_path(&self.cwd, &candidate))
            })
    }
}

fn command_name(text: &str) -> String {
    program_name(&text.replace('\\', "/"))
}

fn is_cmdlet_shaped(name: &str) -> bool {
    name.split_once('-').is_some_and(|(verb, noun)| {
        !verb.is_empty()
            && !noun.is_empty()
            && verb.chars().all(|c| c.is_ascii_alphabetic())
            && noun.chars().all(|c| c.is_ascii_alphanumeric())
    })
}

enum Kind {
    ReadOnly,
    Backlog,
    ChangeDir,
    Posix(Verb),
    Script,
    Executing,
    Mutating,
    Expression,
    External,
}

fn kind_of(name: &str) -> Kind {
    let lowered = name.to_lowercase();
    if lowered == "backlog" || lowered == "just" {
        return Kind::Backlog;
    }
    if ReadOnlyCommand::parse(&lowered).is_some() {
        return Kind::ReadOnly;
    }
    if DirectoryChange::parse(&lowered).is_some() {
        return Kind::ChangeDir;
    }
    if let Some(verb) = Verb::parse(&lowered)
        && (!verb.is_mutating() || matches!(verb, Verb::Sed | Verb::Dd))
    {
        return Kind::Posix(verb);
    }
    if ScriptCommand::parse(&lowered).is_some() {
        return Kind::Script;
    }
    if ExecutingCommand::parse(&lowered).is_some() {
        return Kind::Executing;
    }
    if MutatingCommand::parse(&lowered).is_some() || Verb::parse(&lowered).is_some() {
        return Kind::Mutating;
    }
    if lowered.starts_with(['$', '[']) || is_cmdlet_shaped(&lowered) {
        return Kind::Expression;
    }
    Kind::External
}

fn leading_command<'a>(words: &'a [Word], variables: &Variables) -> Option<(Resolved, &'a [Word])> {
    let mut rest = words;
    while let Some((first, tail)) = rest.split_first() {
        if first.raw() == CALL_OPERATOR {
            rest = tail;
        } else {
            return Some((first.resolve(variables), tail));
        }
    }
    None
}

pub fn classify(source: &str, cwd: &Utf8Path, backlogs: &Backlogs) -> Verdict {
    let statements = parse(source);
    let mut walk = Walk {
        cwd: cwd.to_path_buf(),
        variables: Variables::seeded(cwd),
        backlogs,
    };
    let mut verdict = Verdict::Allow;
    let mut tainted = false;
    for (index, statement) in statements.iter().enumerate() {
        if !statement.piped {
            tainted = false;
        }
        let tainted_before = tainted;
        for target in &statement.redirects {
            let resolved = target.resolve(&walk.variables);
            if resolved.text != REDIRECT_SINK && walk.hits(&resolved) {
                return Verdict::Deny(DeniedVerb::Redirect);
            }
        }
        if let Some(first) = statement.words.first()
            && first.raw().starts_with('$')
        {
            let separate = statement.words.get(1).is_some_and(|word| word.raw() == "=");
            let assigned = if separate {
                let value = (statement.words.len() == 3)
                    .then(|| statement.words.get(2))
                    .flatten();
                Some((first.raw(), value.cloned()))
            } else if statement.words.len() == 1 {
                first
                    .split_assignment()
                    .map(|(name, value)| (name, Some(value)))
            } else {
                None
            };
            if let Some((name, value)) = assigned {
                let resolved = value.map(|word| word.resolve(&walk.variables));
                walk.variables.set(
                    &name,
                    resolved
                        .filter(|resolved| !resolved.unresolved)
                        .map(|resolved| resolved.text),
                );
                continue;
            }
        }
        let Some((command, args)) = leading_command(&statement.words, &walk.variables) else {
            continue;
        };
        let resolved_args: Vec<Resolved> = args
            .iter()
            .map(|word| word.resolve(&walk.variables))
            .collect();
        let own_targets = resolved_args.iter().any(|arg| walk.hits(arg));
        let name = if command.unresolved {
            command.text.clone()
        } else {
            command_name(&command.text)
        };
        let normalised_args = || -> Vec<Cow<'_, str>> {
            resolved_args
                .iter()
                .map(|arg| Cow::Owned(arg.text.replace('\\', "/")))
                .collect()
        };
        let found = match kind_of(&name) {
            Kind::ReadOnly => Verdict::Allow,
            Kind::External => {
                if resolved_args.iter().any(|arg| walk.hits_an_entry(arg)) {
                    Verdict::Deny(DeniedVerb::Cmdlet)
                } else {
                    Verdict::Allow
                }
            }
            Kind::Backlog => {
                let mut words = vec![command.text.clone()];
                words.extend(resolved_args.iter().map(|arg| arg.text.clone()));
                let words: Vec<Cow<'_, str>> = words.into_iter().map(Cow::Owned).collect();
                reseal_of(&words).map_or(Verdict::Allow, Verdict::Ask)
            }
            Kind::ChangeDir => {
                if let Some(target) = resolved_args
                    .iter()
                    .find(|arg| !arg.text.starts_with('-') && !arg.unresolved)
                {
                    walk.cwd = real_path(&walk.cwd, &target.text.replace('\\', "/"));
                }
                Verdict::Allow
            }
            Kind::Posix(verb) => {
                let scan = Scan {
                    backlogs,
                    cwd: &walk.cwd,
                    whole: source,
                };
                scan.verdict_for(verb, &normalised_args())
            }
            Kind::Script => {
                let mutating_ahead = statements.iter().skip(index + 1).any(|later| {
                    leading_command(&later.words, &walk.variables).is_some_and(
                        |(later_command, _)| {
                            matches!(
                                kind_of(&command_name(&later_command.text)),
                                Kind::Mutating | Kind::Executing
                            )
                        },
                    )
                });
                if (tainted_before || own_targets) && mutating_ahead {
                    Verdict::Deny(DeniedVerb::Cmdlet)
                } else {
                    Verdict::Allow
                }
            }
            Kind::Executing => {
                let inline = resolved_args
                    .iter()
                    .map(|arg| arg.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                let nested = classify(&inline, &walk.cwd, backlogs);
                if own_targets || (tainted_before && statement.piped) {
                    Verdict::Deny(DeniedVerb::Cmdlet)
                } else {
                    nested
                }
            }
            Kind::Mutating => {
                let consumes_pipeline = tainted_before
                    && statement.piped
                    && takes_pipeline_paths(&name, &resolved_args);
                if own_targets || consumes_pipeline {
                    Verdict::Deny(DeniedVerb::Cmdlet)
                } else {
                    Verdict::Allow
                }
            }
            Kind::Expression => {
                if own_targets {
                    Verdict::Deny(DeniedVerb::Cmdlet)
                } else {
                    Verdict::Allow
                }
            }
        };
        verdict = verdict.or(found);
        if matches!(verdict, Verdict::Deny(_)) {
            return verdict;
        }
        tainted |= own_targets;
    }
    verdict
}

fn takes_pipeline_paths(name: &str, args: &[Resolved]) -> bool {
    let lowered = name.to_lowercase();
    ContentSink::parse(&lowered).is_none() || args.iter().all(|arg| arg.text.starts_with('-'))
}
