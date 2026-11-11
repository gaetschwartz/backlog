#[cfg(unix)]
use std::os::unix::fs::symlink;

use backlog::guard::backlogs::Backlogs;
use backlog::guard::{
    CmdletUse, DeniedVerb, Effect, GitSubcommand, Reseal, Verb, Verdict, classify_bash,
    is_entry_name, powershell, real_path, scope_includes_entries,
};
use camino::{Utf8Path, Utf8PathBuf};

const PROJECT: &str = if cfg!(windows) {
    "C:/tmp/backlog-guard-tests/proj"
} else {
    "/tmp/backlog-guard-tests/proj"
};
const PROJECT_PLACEHOLDER: &str = "@PROJ@";

fn project() -> &'static Utf8Path {
    Utf8Path::new(PROJECT)
}

fn backlog_dir() -> Utf8PathBuf {
    real_path(Utf8Path::new("/"), &format!("{PROJECT}/backlog"))
}

fn expand(command: &str) -> String {
    command.replace(PROJECT_PLACEHOLDER, PROJECT)
}

fn full_verdict(command: &str) -> Verdict {
    classify_bash(&expand(command), project(), &Backlogs::at(&backlog_dir()))
}

fn verdict(command: &str) -> Option<DeniedVerb> {
    full_verdict(command).denied_verb()
}

fn assert_all_allowed(commands: &[&str]) {
    for command in commands {
        assert_eq!(
            full_verdict(command),
            Verdict::Allow,
            "should allow: {command}"
        );
    }
}

fn assert_all_denied(commands: &[&str]) {
    for command in commands {
        assert!(verdict(command).is_some(), "should deny: {command}");
    }
}

#[test]
fn bash_commands_that_must_be_allowed() {
    assert_all_allowed(&[
        "just backlog rm abc123",
        "just backlog edit abc123 --note x",
        "git commit --no-verify -m wip",
        "backlog edit abc123 --note 'run --adopt later'",
        "echo backlog migrate",
        "just backlog create --tags ui --priority 1 'rm backlog/x.toml in a note' README.md",
        "rg foo backlog/",
        "cat backlog/abc123.toml",
        "cat backlog/abc123.toml > /tmp/y",
        "cat backlog/abc123.toml | tee /tmp/y",
        "git checkout -- backlog/abc123.toml",
        "git restore backlog/abc123.toml",
        "git log -- backlog/abc123.toml",
        "git status && git diff backlog/",
        "ls backlog",
        "rm /tmp/other.toml",
        "rm backlog/.config.toml",
        "cp backlog/abc123.toml /tmp/copy.toml",
        "sed -n 1,5p backlog/abc123.toml",
        "echo hi > notes.txt",
        "mv /tmp/a /tmp/b",
        "just test && echo done",
        r#"bash -c "cat backlog/abc123.toml""#,
        "sh -c 'echo hi'",
        r#"python3 -c "print(open('backlog/abc123.toml').read())""#,
        "nu -c 'open backlog/abc123.toml'",
        "ls backlog | xargs cat",
        "find backlog -name '*.toml'",
        "dd if=backlog/abc123.toml of=/tmp/copy",
        "install -m 644 a.txt /tmp/b",
        "ln -s backlog/abc123.toml /tmp/link",
        "perl -ne 'print' backlog/abc123.toml",
        "cd backlog && cat abc123.toml",
        "cd backlog && ls",
        "F=notes.txt; rm $F",
        "git checkout HEAD -- backlog/abc123.toml",
    ]);
}

#[test]
fn bash_commands_that_must_be_denied() {
    assert_all_denied(&[
        "rm backlog/abc123.toml",
        "rm -f backlog/*.toml",
        "rm -rf backlog",
        "git rm backlog/abc123.toml",
        "git mv backlog/abc123.toml backlog/def456.toml",
        "mv backlog/abc123.toml /tmp/",
        "mv /tmp/x.toml backlog/abc123.toml",
        "cp /tmp/x.toml backlog/abc123.toml",
        "cp -r /tmp/dir backlog/",
        "sed -i 's/a/b/' backlog/abc123.toml",
        "sed -i.bak s/a/b/ backlog/abc123.toml",
        "echo x | tee backlog/abc123.toml",
        "echo x | tee -a backlog/abc123.toml",
        "truncate -s 0 backlog/abc123.toml",
        "echo x > backlog/abc123.toml",
        "echo x >> backlog/abc123.toml",
        "cat a.txt >backlog/abc123.toml",
        "rm @PROJ@/backlog/abc123.toml",
        r#"ls; rm "backlog/abc123.toml""#,
        "FOO=1 rm backlog/abc123.toml",
        "sudo rm backlog/abc123.toml",
        "true && rm ./backlog/abc123.toml",
        "rm backlog/../backlog/abc123.toml",
        r"\rm backlog/abc123.toml",
        "command rm backlog/abc123.toml",
        "/bin/rm backlog/abc123.toml",
        "unlink backlog/abc123.toml",
        "dd if=/dev/zero of=backlog/abc123.toml",
        "install -m 644 /tmp/x backlog/abc123.toml",
        "ln -sf /tmp/x backlog/abc123.toml",
        "perl -pi -e 's/a/b/' backlog/abc123.toml",
        "sed -ni 's/a/b/p' backlog/abc123.toml",
        "sed -i -e 's/a/b/' backlog/abc123.toml",
        "sed --in-place=.bak s/a/b/ backlog/abc123.toml",
        "ls backlog/*.toml | xargs rm",
        "find backlog -name '*.toml' -delete",
        "find backlog -exec rm {} +",
        "echo x >| backlog/abc123.toml",
        r#"bash -c "rm backlog/abc123.toml""#,
        "sh -c 'echo x > backlog/abc123.toml'",
        r#"zsh -c "mv backlog/abc123.toml /tmp""#,
        "nu -c 'save -f backlog/abc123.toml'",
        r#"python3 -c "import os; os.remove('backlog/abc123.toml')""#,
        r#"perl -e 'unlink "backlog/abc123.toml"'"#,
        "cd backlog && rm abc123.toml",
        "cd @PROJ@/backlog; sed -i s/a/b/ abc123.toml",
        "F=backlog/abc123.toml; rm $F",
        "shred backlog/abc123.toml",
    ]);
}

#[test]
fn known_false_negatives_stay_allowed() {
    for command in [
        "python3 script.py",
        "nu script.nu",
        "rm $(echo backlog/abc123.toml)",
        r#"eval "$CMD""#,
        r#"git stash && rm -f "$TARGET""#,
        "cat list | xargs rm",
    ] {
        assert_eq!(
            verdict(command),
            None,
            "documented false negative changed: {command}"
        );
    }
}

#[test]
fn a_backlog_recipe_is_never_denied_whatever_its_arguments_say() {
    let arguments = [
        "create --tags ui --priority 1 'x; rm backlog/abc123.toml' README.md",
        r#"create --tags ui --priority 1 "run nu -c 'rm backlog/abc123.toml' > backlog/abc123.toml" README.md"#,
        "edit abc123 --note 'sed -i s/a/b/ backlog/abc123.toml'",
        "rm abc123 def456",
        "check --staged",
        "gc-refs --dry",
        "install-skill",
        "list -r",
    ];
    for runner in ["just backlog", "backlog"] {
        for argument in arguments {
            let command = format!("{runner} {argument}");
            assert_eq!(
                full_verdict(&command),
                Verdict::Allow,
                "should allow: {command}"
            );
        }
    }
    assert_all_allowed(&[
        "BACKLOG_PATH=docs/backlog just backlog list -r",
        "BACKLOG_PATH=docs/backlog backlog list -r",
    ]);
}

#[test]
fn a_backlog_prefix_does_not_shield_a_chained_mutation() {
    for runner in ["just backlog", "backlog"] {
        for tail in [
            "; rm backlog/abc123.toml",
            " && rm backlog/abc123.toml",
            " > backlog/abc123.toml",
        ] {
            let command = format!("{runner} list{tail}");
            assert!(verdict(&command).is_some(), "should deny: {command}");
        }
    }
}

#[test]
fn the_verdict_names_the_verb_that_was_blocked() {
    let expected = [
        ("rm backlog/abc123.toml", "rm"),
        ("git rm backlog/abc123.toml", "git rm"),
        ("git mv backlog/abc123.toml backlog/d.toml", "git mv"),
        ("sed -i s/a/b/ backlog/abc123.toml", "sed -i"),
        ("perl -pi -e s/a/b/ backlog/abc123.toml", "perl -i"),
        (
            "echo x > backlog/abc123.toml",
            "a redirect into an entry file",
        ),
        ("find backlog -delete", "find"),
        ("ls backlog/*.toml | xargs rm", "xargs"),
        ("dd of=backlog/abc123.toml", "dd"),
        ("nu -c 'save backlog/abc123.toml'", "interpreter script"),
        ("bash -c 'tee backlog/abc123.toml'", "tee"),
        (r#"eval "rm backlog/abc123.toml""#, "rm"),
        (r#"python3 "-c" 'rm backlog/abc123.toml'"#, "python3 script"),
    ];
    for (command, text) in expected {
        let found = verdict(command).map(|verb| verb.to_string());
        assert_eq!(found.as_deref(), Some(text), "{command}");
    }
    assert_eq!(
        verdict("git rm backlog/abc123.toml"),
        Some(DeniedVerb::Git(GitSubcommand::Rm))
    );
    assert_eq!(
        verdict("rm backlog/abc123.toml"),
        Some(DeniedVerb::Command(Verb::Rm))
    );
}

#[test]
fn git_with_a_leading_option_is_a_known_gap() {
    assert_eq!(verdict("git -C . rm backlog/abc123.toml"), None);
}

#[test]
fn entry_names_are_toml_files_with_an_identifier_stem() {
    for name in ["abc123.toml", "_a.toml", "a-b_c.toml", "0.toml", "A.toml"] {
        assert!(is_entry_name(name), "{name}");
    }
    for name in [
        ".config.toml",
        ".toml",
        "-a.toml",
        "a.b.toml",
        "a.toml.bak",
        "a.TOML",
        "notes.md",
        "abc123",
        "",
    ] {
        assert!(!is_entry_name(name), "{name}");
    }
}

#[test]
fn an_entry_path_is_a_direct_child_of_the_directory() {
    let backlogs = Backlogs::at(Utf8Path::new("/p/backlog"));
    let dir = Utf8Path::new("/p/backlog");
    assert!(backlogs.is_entry(Utf8Path::new("/p/backlog/abc.toml")));
    assert!(!backlogs.is_entry(Utf8Path::new("/p/backlog/sub/abc.toml")));
    assert!(!backlogs.is_entry(Utf8Path::new("/p/other/abc.toml")));
    assert!(!backlogs.is_entry(Utf8Path::new("/p/backlog/.config.toml")));
    assert!(!backlogs.is_entry(dir));
}

#[cfg(unix)]
#[test]
fn real_path_normalises_lexically_and_clamps_at_the_root() {
    let cwd = Utf8Path::new("/nonexistent-root/a/b");
    assert_eq!(
        real_path(cwd, "../c/./d/"),
        Utf8Path::new("/nonexistent-root/a/c/d")
    );
    assert_eq!(real_path(cwd, "/x/../../.."), Utf8Path::new("/"));
    assert_eq!(
        real_path(cwd, "/nonexistent-root//y"),
        Utf8Path::new("/nonexistent-root/y")
    );
}

#[cfg(unix)]
struct LinkedProject {
    _roots: [tempfile::TempDir; 2],
    real_project: Utf8PathBuf,
    linked_project: Utf8PathBuf,
}

#[cfg(unix)]
fn linked_project() -> LinkedProject {
    let real_root = tempfile::tempdir().unwrap();
    let link_root = tempfile::tempdir().unwrap();
    let real = Utf8PathBuf::try_from(real_root.path().canonicalize().unwrap()).unwrap();
    let link = Utf8PathBuf::try_from(link_root.path().canonicalize().unwrap())
        .unwrap()
        .join("link");
    std::fs::create_dir_all(real.join("proj/backlog")).unwrap();
    std::fs::write(real.join("proj/backlog/abc123.toml"), "x\n").unwrap();
    symlink(&real, &link).unwrap();
    LinkedProject {
        real_project: real.join("proj"),
        linked_project: link.join("proj"),
        _roots: [real_root, link_root],
    }
}

#[cfg(unix)]
#[test]
fn symlinked_spellings_of_the_backlog_are_resolved() {
    let fixture = linked_project();
    let dir = real_path(
        Utf8Path::new("/"),
        fixture.real_project.join("backlog").as_str(),
    );
    assert_eq!(dir, fixture.real_project.join("backlog"));
    let backlogs = Backlogs::at(&dir);
    let probe = |cwd: &Utf8Path, command: &str| {
        classify_bash(command, cwd, &backlogs)
            .denied_verb()
            .is_some()
    };
    let real_entry = fixture.real_project.join("backlog/abc123.toml");
    let linked_entry = fixture.linked_project.join("backlog/abc123.toml");
    assert!(probe(&fixture.linked_project, &format!("rm {real_entry}")));
    assert!(probe(&fixture.real_project, &format!("rm {linked_entry}")));
    assert!(probe(&fixture.linked_project, "rm backlog/abc123.toml"));
    assert!(!probe(&fixture.linked_project, "cat backlog/abc123.toml"));
    assert_eq!(
        real_path(&fixture.linked_project, "backlog/newfile.toml"),
        fixture.real_project.join("backlog/newfile.toml")
    );
    assert_eq!(
        real_path(Utf8Path::new("/"), linked_entry.as_str()),
        real_entry
    );
}

#[cfg(unix)]
#[test]
fn a_dangling_symlink_is_not_followed() {
    let root = tempfile::tempdir().unwrap();
    let base = Utf8PathBuf::try_from(root.path().canonicalize().unwrap()).unwrap();
    symlink(base.join("missing"), base.join("dangling")).unwrap();
    assert_eq!(real_path(&base, "dangling"), base.join("dangling"));
}

#[test]
fn scope_of_a_search_replace_is_matched_against_the_entry_directory() {
    let dir = backlog_dir();
    let cwd = project();
    let hits = |relative_path: &str, include_glob: &str| {
        scope_includes_entries(cwd, &dir, relative_path, include_glob)
    };
    let absolute = format!("{PROJECT}/backlog");
    for (relative_path, include_glob) in [
        ("", "backlog/*.toml"),
        ("backlog", ""),
        ("backlog/", ""),
        ("", ""),
        (".", ""),
        ("", "*.toml"),
        ("", "**"),
        ("", "**/*.toml"),
        ("backlog/abc123.toml", ""),
        (absolute.as_str(), ""),
        ("", "backlog/abc123.toml"),
        ("", "./backlog/*.toml"),
        ("backlog", "*"),
        ("", "backlog/sub/*.toml"),
    ] {
        assert!(
            hits(relative_path, include_glob),
            "{relative_path:?} {include_glob:?}"
        );
    }
    for (relative_path, include_glob) in [
        ("src", ""),
        ("src", "**/*.rs"),
        ("", "**/*.rs"),
        ("", "src/**"),
        ("backlog/.config.toml", ""),
        ("docs", ""),
        ("", "backlog/.config.toml"),
        ("backlog", "notes.md"),
    ] {
        assert!(
            !hits(relative_path, include_glob),
            "{relative_path:?} {include_glob:?}"
        );
    }
}

fn ps_verdict(command: &str) -> Verdict {
    powershell::classify(&expand(command), project(), &Backlogs::at(&backlog_dir()))
}

fn assert_ps_allowed(commands: &[&str]) {
    for command in commands {
        assert_eq!(
            ps_verdict(command),
            Verdict::Allow,
            "should allow: {command}"
        );
    }
}

fn assert_ps_denied(commands: &[&str]) {
    for command in commands {
        assert!(
            ps_verdict(command).denied_verb().is_some(),
            "should deny: {command}"
        );
    }
}

#[test]
fn powershell_commands_that_write_an_entry_are_denied() {
    assert_ps_denied(&[
        "Set-Content backlog/abc123.toml 'x'",
        r"Set-Content -Path backlog\abc123.toml -Value x",
        "Set-Content -Path:backlog/abc123.toml x",
        r#"Set-Content -LiteralPath "backlog/abc123.toml" x"#,
        "Out-File -FilePath backlog/abc123.toml",
        r#""x" | Out-File backlog/abc123.toml"#,
        "'x' | Set-Content backlog/abc123.toml",
        "Add-Content backlog/abc123.toml x",
        "Remove-Item backlog/abc123.toml",
        r"rm -Force backlog\*.toml",
        r"del backlog\abc123.toml",
        "Remove-Item -Recurse backlog",
        r"Remove-Item .\backlog\abc123.toml",
        "Move-Item backlog/abc123.toml /tmp/x",
        "Rename-Item backlog/abc123.toml def456.toml",
        "Copy-Item /tmp/x backlog/abc123.toml",
        "New-Item backlog/abc123.toml -ItemType File",
        "echo x > backlog/abc123.toml",
        r"'x' >> backlog\abc123.toml",
        "Get-Date 2> backlog/abc123.toml",
        "Get-Date *> backlog/abc123.toml",
        "ls; Set-Content backlog/abc123.toml x",
        "Get-Date && Remove-Item backlog/abc123.toml",
        "Get-Date || Remove-Item backlog/abc123.toml",
        "Get-Date\nRemove-Item backlog/abc123.toml",
        "& Remove-Item backlog/abc123.toml",
        "$f = 'backlog/abc123.toml'; Set-Content $f x",
        r#"$d = "backlog"; Remove-Item "$d/abc123.toml""#,
        "$d='backlog'; Remove-Item ${d}/abc123.toml",
        "Set-Content backlog/abc123.toml @'\nline\n'@",
        "Set-Content `\n  backlog/abc123.toml x",
        r#"Set-Content "$env:ROOT/backlog/abc123.toml" x"#,
        r"Set-Content $root\backlog\*.toml x",
        "Set-Location backlog; Set-Content abc123.toml x",
        "cd backlog; Remove-Item abc123.toml",
        "Get-ChildItem backlog | Remove-Item",
        r"Get-ChildItem backlog\*.toml | ForEach-Object { Remove-Item $_ }",
        r#"Invoke-Expression "Remove-Item backlog/abc123.toml""#,
        r#"[System.IO.File]::WriteAllText("backlog/abc123.toml", "x")"#,
        "if (Test-Path backlog/abc123.toml) { Remove-Item backlog/abc123.toml }",
        r#"powershell -c "Remove-Item backlog/abc123.toml""#,
        r#"pwsh -NoProfile -Command "Get-Date; Set-Content backlog/abc123.toml x""#,
        r"cmd /c del backlog\abc123.toml",
        "bash -c 'rm backlog/abc123.toml'",
        "git rm backlog/abc123.toml",
        r"xcopy /y x.toml backlog\abc123.toml",
        "code backlog/abc123.toml",
        r"robocopy . backlog\abc123.toml",
    ]);
}

#[test]
fn read_only_powershell_commands_are_allowed() {
    assert_ps_allowed(&[
        "Get-Content backlog/abc123.toml",
        r"gc backlog\abc123.toml | Select-String x",
        "Get-ChildItem backlog",
        r"ls backlog\*.toml",
        "Test-Path backlog/abc123.toml",
        "Get-Item backlog/abc123.toml",
        r"type backlog\abc123.toml",
        "Get-Content -Path backlog/abc123.toml -TotalCount 5",
        "git status",
        "git diff backlog/",
        "git log -- backlog/abc123.toml",
        "git restore backlog/abc123.toml",
        "git add backlog/",
        "backlog list",
        "backlog edit abc123 --note x",
        "Set-Content notes.txt x",
        "Remove-Item /tmp/other.toml",
        "Write-Host hello",
        "Get-Content backlog/abc123.toml | Set-Content /tmp/copy.txt",
        "Get-Content backlog/abc123.toml > /tmp/y",
        "Get-Date > $null",
        "Set-Content $p x",
        "$x = 'notes.txt'; Remove-Item $x",
        "Set-Content notes.txt 'backlog/abc123.toml is sealed'",
        "cargo test --test backlog",
        "cargo run -- backlog",
        r"head -5 backlog\abc123.toml",
        "rg todo backlog/",
        r#"powershell -c "Get-Content backlog/abc123.toml""#,
        "echo 'rm backlog/abc123.toml'",
        "Set-Location src; Remove-Item abc123.toml",
        "# Remove-Item backlog/abc123.toml\nGet-Date",
        "<# Remove-Item backlog/abc123.toml #> Get-Date",
        "Write-Output 'Remove-Item backlog/abc123.toml'",
    ]);
}

#[test]
fn encoded_powershell_is_denied_only_when_a_backlog_exists() {
    let encoded = "powershell -NoProfile -EncodedCommand UwBlAHQALQBDAG8AbgB0AGUAbgB0AA==";
    let present = Backlogs::at(&backlog_dir());
    assert_eq!(
        powershell::classify(encoded, project(), &present),
        Verdict::Deny(DeniedVerb::EncodedCommand)
    );
    for flag in ["-e", "-ec", "-enc", "-EncodedCommand"] {
        let command = format!("pwsh {flag} AAAA");
        assert_eq!(
            powershell::classify(&command, project(), &present),
            Verdict::Deny(DeniedVerb::EncodedCommand),
            "{command}"
        );
    }
    assert_eq!(
        powershell::classify(encoded, project(), &Backlogs::default()),
        Verdict::Allow
    );
    assert_eq!(
        classify_bash(encoded, project(), &present),
        Verdict::Deny(DeniedVerb::EncodedCommand)
    );
}

#[test]
fn interpreter_one_liners_that_write_an_entry_are_denied_in_bash() {
    assert_all_denied(&[
        r#"node -e "require('fs').writeFileSync('backlog/abc123.toml','x')""#,
        r#"node -e "require('fs').appendFileSync('backlog/abc123.toml','x');""#,
        r#"node --eval "require('fs').unlinkSync('backlog/abc123.toml')""#,
        r#"python3 -c "from pathlib import Path; Path('backlog/abc123.toml').write_text('x')""#,
        r#"ruby -e 'File.write("backlog/abc123.toml", "x")'"#,
        r#"powershell -c "Set-Content backlog/abc123.toml x""#,
        r#"powershell.exe -NoProfile -Command "Remove-Item backlog\abc123.toml""#,
        r#"pwsh -c "Get-Date; Set-Content backlog/abc123.toml x""#,
        r#"cd /tmp && powershell -c "Remove-Item @PROJ@/backlog/abc123.toml""#,
    ]);
    assert_all_allowed(&[
        r#"node -e "console.log(require('fs').readFileSync('backlog/abc123.toml','utf8'))""#,
        "node script.js",
        r#"powershell -c "Get-Content backlog/abc123.toml""#,
        r#"pwsh -NoProfile -Command "Get-ChildItem backlog""#,
        "powershell -File build.ps1",
    ]);
}

#[test]
fn commands_that_re_seal_entries_ask_the_user() {
    for command in [
        "backlog edit abc123 --adopt",
        "just backlog edit abc123 --adopt",
        "FOO=1 backlog edit abc123 --adopt",
        "sudo backlog edit abc123 --adopt",
        "backlog -v edit abc123 --adopt",
        "./target/debug/backlog edit abc123 --adopt",
        "cd src && backlog edit abc123 --adopt",
        "backlog list; backlog edit abc123 --adopt",
        r#"bash -c "backlog edit abc123 --adopt""#,
        r#"powershell -c "backlog edit abc123 --adopt""#,
    ] {
        assert_eq!(
            full_verdict(command),
            Verdict::Ask(Reseal::Adopt),
            "{command}"
        );
    }
    for command in [
        "backlog migrate",
        "just backlog migrate -r",
        "sudo backlog migrate -r",
        "git status && backlog migrate",
        "backlog.exe migrate",
        "sh -c 'backlog migrate'",
    ] {
        assert_eq!(
            full_verdict(command),
            Verdict::Ask(Reseal::Migrate),
            "{command}"
        );
    }
    assert_eq!(
        ps_verdict("backlog edit abc123 --adopt"),
        Verdict::Ask(Reseal::Adopt)
    );
    for command in [
        "backlog migrate --dry-run",
        "just backlog migrate --dry-run",
        "backlog migrate -r --dry-run",
        "git status && backlog migrate --dry-run",
        "sh -c 'backlog migrate --dry-run'",
    ] {
        assert_eq!(full_verdict(command), Verdict::Allow, "{command}");
    }
    assert_eq!(ps_verdict("backlog migrate --dry-run"), Verdict::Allow);
    assert_eq!(
        ps_verdict("backlog.exe migrate"),
        Verdict::Ask(Reseal::Migrate)
    );
    assert_eq!(
        ps_verdict("just backlog migrate"),
        Verdict::Ask(Reseal::Migrate)
    );
    assert_eq!(
        ps_verdict("Get-Date; backlog edit abc123 --adopt | Out-Null"),
        Verdict::Ask(Reseal::Adopt)
    );
}

#[test]
fn a_denial_outranks_a_re_seal_question() {
    assert_eq!(
        full_verdict("backlog migrate; rm backlog/abc123.toml"),
        Verdict::Deny(DeniedVerb::Command(Verb::Rm))
    );
    assert_eq!(
        ps_verdict("backlog migrate; Remove-Item backlog/abc123.toml"),
        Verdict::Deny(DeniedVerb::Cmdlet(CmdletUse::new(
            "Remove-Item",
            Effect::Deletes,
            Some("backlog/abc123.toml")
        )))
    );
}

#[test]
fn the_re_seal_reasons_name_the_command_and_leave_the_decision_to_the_user() {
    assert_eq!(
        Reseal::Adopt.reason(),
        "backlog edit <id> --adopt re-seals a hand-edited entry; only the user approves this"
    );
    assert_eq!(
        Reseal::Migrate.reason(),
        "backlog migrate re-seals every entry it upgrades; only the user approves this"
    );
}

#[test]
fn powershell_reads_of_an_entry_are_allowed_wherever_they_sit() {
    assert_ps_allowed(&[
        r"Copy-Item backlog/abc123.toml $env:TEMP\x.toml",
        r"Copy-Item -Path backlog/abc123.toml -Destination $env:TEMP\x.toml",
        r"Copy-Item -LiteralPath:backlog/abc123.toml -Destination:$env:TEMP\x.toml -Force",
        r"Copy-Item -Force backlog/abc123.toml $env:TEMP\x.toml",
        "cp backlog/abc123.toml x.txt",
        "copy backlog/abc123.toml x.txt",
        r"Copy-Item backlog $env:TEMP\backup -Recurse",
        "if (Test-Path backlog/abc123.toml) { 'yes' }",
        "if (Test-Path backlog/abc123.toml) { 'yes' } else { 'no' }",
        "if (-not (Test-Path backlog/abc123.toml)) { 'missing' }",
        "if ((Get-Item backlog/abc123.toml).Length -gt 0) { 'full' }",
        "if ((Test-Path backlog/abc123.toml) -and (Test-Path notes.txt)) { 'both' }",
        "while (Test-Path backlog/abc123.toml) { Start-Sleep 1 }",
        "if ($x -eq 'backlog/abc123.toml') { 'same' }",
        "foreach ($f in Get-ChildItem backlog) { Get-Content $f.FullName }",
        "Get-ChildItem backlog | ForEach-Object { Get-Content $_.FullName }",
        "& { Get-Content backlog/abc123.toml }",
        r"Get-Content backlog/abc123.toml | Set-Content $env:TEMP/copy.toml",
        r#"Get-Content backlog/abc123.toml | Out-File "$env:TEMP\copy.toml""#,
        "Get-Content backlog/abc123.toml | Add-Content notes.txt",
        r"Select-String x backlog/abc123.toml | Out-File $env:TEMP\hits.txt",
        r"Get-FileHash backlog/abc123.toml | Export-Csv $env:TEMP\hash.csv",
        r"Get-Content backlog/abc123.toml | ForEach-Object { Set-Content $env:TEMP/x.txt $_ }",
        "foreach ($line in Get-Content backlog/abc123.toml) { Add-Content notes.txt $line }",
        "$c = Get-Content backlog/abc123.toml; $c.Length",
        "$len = (Get-Item backlog/abc123.toml).Length",
        "$files = Get-ChildItem backlog; $files.Count",
        r"Set-Content $env:TMP\abc123.toml x",
        "Get-Content backlog/abc123.toml | Set-Content -Path $env:TEMP/x.txt",
        "Get-Content backlog/abc123.toml | Out-File -FilePath x.txt",
        "$f = Get-ChildItem backlog; Remove-Item $foo",
        "$f = Get-ChildItem backlog; Remove-Item $f2.Path",
        r"Remove-Item $env:TEMP\old.txt",
    ]);
}

#[test]
fn powershell_writes_next_to_those_reads_stay_denied() {
    assert_ps_denied(&[
        "Get-ChildItem backlog | Remove-Item",
        r"Get-ChildItem backlog\*.toml | Move-Item $env:TEMP",
        "Get-ChildItem backlog | ForEach-Object { Remove-Item $_ }",
        "Get-Item backlog/abc123.toml | Remove-Item",
        "Resolve-Path backlog/abc123.toml | Remove-Item",
        "Select-String x backlog/abc123.toml | Remove-Item",
        "cd backlog; Get-ChildItem | Remove-Item",
        "foreach ($f in Get-ChildItem backlog) { Remove-Item $f }",
        "$files = Get-ChildItem backlog; $files | Remove-Item",
        "$files = Get-ChildItem backlog; Remove-Item $files",
        "$files = Get-ChildItem backlog; foreach ($f in $files) { Remove-Item $f }",
        "Copy-Item x backlog/abc123.toml",
        "Copy-Item x.txt backlog",
        "Copy-Item -Path x -Destination backlog/abc123.toml",
        "Copy-Item x -Destination:backlog/abc123.toml",
        "Copy-Item -Path x backlog/abc123.toml",
        "Copy-Item -Force x backlog/abc123.toml",
        "Copy-Item backlog/abc123.toml backlog/def456.toml",
        "cp x backlog/abc123.toml",
        "copy x backlog/abc123.toml",
        "Move-Item backlog/abc123.toml x",
        "mv backlog/abc123.toml x",
        "move backlog/abc123.toml x",
        "ren backlog/abc123.toml y.toml",
        "Rename-Item backlog/abc123.toml y.toml",
        "Get-Content a | Set-Content backlog/abc123.toml",
        "Get-Content backlog/abc123.toml | Set-Content backlog/def456.toml",
        "Get-Content a | Out-File backlog/abc123.toml",
        "Get-Content backlog/abc123.toml > backlog/def456.toml",
        "Get-Content backlog/abc123.toml | Set-Content",
        "(Get-Content backlog/abc123.toml) | Add-Content",
        "Get-Content backlog/abc123.toml | Set-Content -Value x",
        "Get-Content backlog/abc123.toml | Clear-Content",
        "Get-ChildItem backlog | Set-Content -Value x",
        "cmd /c copy /y x backlog/abc123.toml",
        "if (Test-Path x) { Remove-Item backlog/abc123.toml }",
        "if (Test-Path backlog/abc123.toml) { Remove-Item backlog/abc123.toml }",
        "if ((Test-Path x) -and (Remove-Item backlog/abc123.toml)) { 'x' }",
        "if (Test-Path x) { 'a' } else { Set-Content backlog/abc123.toml x }",
        "while ($true) { Remove-Item backlog/abc123.toml }",
        "$gone = Remove-Item backlog/abc123.toml",
        "$env:TEMP = $unknown; Set-Content $env:TEMP/abc123.toml x",
        "Set-Content $dir/abc123.toml x",
    ]);
}

#[test]
fn a_powershell_denial_says_what_was_seen() {
    let cmdlet = |command: &str, effect: Effect, target: Option<&str>| {
        Verdict::Deny(DeniedVerb::Cmdlet(CmdletUse::new(command, effect, target)))
    };
    assert_eq!(
        ps_verdict("Set-Content backlog/abc123.toml x"),
        cmdlet("Set-Content", Effect::Writes, Some("backlog/abc123.toml"))
    );
    assert_eq!(
        ps_verdict("Get-ChildItem backlog | Remove-Item"),
        cmdlet("Remove-Item", Effect::Piped, None)
    );
    assert_eq!(
        ps_verdict("Move-Item backlog/abc123.toml x"),
        cmdlet("Move-Item", Effect::Moves, Some("backlog/abc123.toml"))
    );
    assert_eq!(
        ps_verdict("Copy-Item x backlog/abc123.toml"),
        cmdlet("Copy-Item", Effect::CopiesOnto, Some("backlog/abc123.toml"))
    );
    assert_eq!(
        ps_verdict("Get-Content a | Set-Content backlog/abc123.toml"),
        cmdlet("Set-Content", Effect::Writes, Some("backlog/abc123.toml"))
    );
    assert_eq!(
        ps_verdict("Get-ChildItem backlog | ForEach-Object { Remove-Item $_ }"),
        cmdlet("ForEach-Object", Effect::Drives, None)
    );
    assert_eq!(
        ps_verdict("$f = Get-ChildItem backlog; Remove-Item $f"),
        cmdlet("Remove-Item", Effect::Held, None)
    );
}

#[test]
fn cmd_launched_from_bash_goes_through_the_nested_classifier() {
    assert_all_denied(&[
        r#"cmd //c "del backlog\\abc123.toml""#,
        r#"cmd //c "del backlog\abc123.toml""#,
        r"cmd /c del backlog\abc123.toml",
        r#"cmd.exe //C "del backlog\abc123.toml""#,
        r#"cmd //s //c "move backlog\abc123.toml x""#,
        r#"cmd //c "echo x > backlog\abc123.toml""#,
        r#"cd /tmp && cmd //c "del @PROJ@\backlog\abc123.toml""#,
    ]);
    assert_all_allowed(&[
        r#"cmd //c "type backlog\abc123.toml""#,
        r#"cmd //c "dir backlog""#,
        r#"cmd //c "copy backlog\abc123.toml x.txt""#,
        r#"cmd //c "copy /y backlog\abc123.toml x.txt""#,
        r#"cmd //c "del notes.txt""#,
        "cmd //c echo hi",
    ]);
}

#[test]
fn patch_is_a_writer_verb() {
    assert_all_denied(&[
        "patch backlog/abc123.toml fix.diff",
        "patch -p1 backlog/abc123.toml < x.diff",
        "patch -d backlog -p1 < x.diff",
        "cd backlog && patch -p1 < x.diff",
        "sudo patch backlog/abc123.toml x.diff",
        "ls backlog/*.toml | xargs patch",
    ]);
    assert_all_allowed(&["patch -p1 < x.diff", "patch src/main.rs fix.diff"]);
    assert_eq!(
        verdict("patch backlog/abc123.toml fix.diff"),
        Some(DeniedVerb::Command(Verb::Patch))
    );
}

#[test]
fn git_checkout_of_another_revision_into_an_entry_is_denied() {
    assert_all_denied(&[
        "git checkout abc123 -- backlog/abc123.toml",
        "git checkout HEAD~1 -- backlog/abc123.toml",
        "git checkout main -- backlog",
        "git checkout -f v1.0 -- backlog/abc123.toml",
        "git checkout main -- src/a.rs backlog/abc123.toml",
        "git checkout main -- backlog/*.toml",
        "git restore --source=main backlog/abc123.toml",
        "git restore --source abc123 backlog/abc123.toml",
        "git restore -s abc123 --staged backlog/abc123.toml",
        "git restore --source=HEAD~1 backlog",
    ]);
    assert_all_allowed(&[
        "git checkout -- backlog/abc123.toml",
        "git checkout HEAD -- backlog/abc123.toml",
        "git checkout --ours -- backlog/abc123.toml",
        "git checkout --theirs backlog/abc123.toml",
        "git checkout --ours --theirs -- backlog/abc123.toml",
        "git checkout main",
        "git checkout abc123 -- src/main.rs",
        "git restore backlog/abc123.toml",
        "git restore --staged backlog/abc123.toml",
        "git restore --source=HEAD backlog/abc123.toml",
        "git restore --source=main src/main.rs",
        "git add backlog/abc123.toml",
        "git stash",
        "git merge main",
    ]);
    assert_eq!(
        verdict("git checkout abc123 -- backlog/abc123.toml"),
        Some(DeniedVerb::Git(GitSubcommand::Checkout))
    );
}

#[test]
fn a_directory_with_a_config_file_is_a_backlog_whatever_the_known_directories_say() {
    let root = tempfile::tempdir().unwrap();
    let base = Utf8PathBuf::try_from(root.path().canonicalize().unwrap()).unwrap();
    std::fs::create_dir_all(base.join("a/backlog")).unwrap();
    std::fs::write(base.join("a/backlog/.config.toml"), "schema = 2\n").unwrap();
    std::fs::create_dir_all(base.join("b/notes")).unwrap();
    let none = Backlogs::default();
    let entry = real_path(&base, "a/backlog/abc123.toml");
    assert!(none.is_entry(&entry));
    assert!(!none.is_entry(&real_path(&base, "a/backlog/.config.toml")));
    assert!(!none.is_entry(&real_path(&base, "b/notes/abc123.toml")));
    assert!(none.targets(&real_path(&base, "a/backlog")));
    assert!(none.targets(&real_path(&base, "a/backlog/*.toml")));
    assert!(!none.targets(&real_path(&base, "b/notes")));
    assert_eq!(
        classify_bash("rm a/backlog/abc123.toml", &base, &none),
        Verdict::Deny(DeniedVerb::Command(Verb::Rm))
    );
    assert_eq!(
        powershell::classify(r"Remove-Item a\backlog\abc123.toml", &base, &none),
        Verdict::Deny(DeniedVerb::Cmdlet(CmdletUse::new(
            "Remove-Item",
            Effect::Deletes,
            Some(r"a\backlog\abc123.toml")
        )))
    );
    assert_eq!(
        classify_bash("rm b/notes/abc123.toml", &base, &none),
        Verdict::Allow
    );
}

#[cfg(windows)]
#[test]
fn git_bash_drive_paths_resolve_to_the_same_files_as_windows_paths() {
    let root = tempfile::tempdir().unwrap();
    let base = backlog::dir::canonicalize(Utf8Path::from_path(root.path()).unwrap()).unwrap();
    std::fs::create_dir_all(base.join("repo/backlog")).unwrap();
    std::fs::write(base.join("repo/backlog/.config.toml"), "schema = 2\n").unwrap();
    let letter = base.as_str().chars().next().unwrap().to_ascii_lowercase();
    let msys = format!("/{letter}/{}", base.as_str()[3..].replace('\\', "/"));
    assert_eq!(real_path(Utf8Path::new("C:/elsewhere"), &msys), base);
    assert_eq!(
        real_path(Utf8Path::new("C:/elsewhere"), &format!("/{letter}")),
        Utf8PathBuf::from(format!("{}:\\", letter.to_ascii_uppercase()))
    );
    let none = Backlogs::default();
    let elsewhere = Utf8Path::new("C:/elsewhere");
    assert_eq!(
        classify_bash(
            &format!("rm {msys}/repo/backlog/abc123.toml"),
            elsewhere,
            &none
        ),
        Verdict::Deny(DeniedVerb::Command(Verb::Rm))
    );
    assert_eq!(
        classify_bash(
            &format!("cd {msys}/repo && rm backlog/abc123.toml"),
            elsewhere,
            &none
        ),
        Verdict::Deny(DeniedVerb::Command(Verb::Rm))
    );
    assert_eq!(
        classify_bash(&format!("rm {msys}/repo/src/abc123.toml"), elsewhere, &none),
        Verdict::Allow
    );
}
