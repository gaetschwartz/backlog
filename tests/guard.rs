#[cfg(unix)]
use std::os::unix::fs::symlink;

use backlog::guard::{
    DeniedVerb, GitSubcommand, Verb, classify_bash, is_entry_name, is_entry_path, real_path,
    scope_includes_entries,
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

fn verdict(command: &str) -> Option<DeniedVerb> {
    classify_bash(&expand(command), project(), &backlog_dir()).verb
}

fn assert_all_allowed(commands: &[&str]) {
    for command in commands {
        assert_eq!(verdict(command), None, "should allow: {command}");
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
        "just backlog migrate --dry-run",
        "backlog migrate",
        "just backlog edit abc123 --note x",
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
            assert_eq!(verdict(&command), None, "should allow: {command}");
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
    let dir = Utf8Path::new("/p/backlog");
    assert!(is_entry_path(dir, Utf8Path::new("/p/backlog/abc.toml")));
    assert!(!is_entry_path(
        dir,
        Utf8Path::new("/p/backlog/sub/abc.toml")
    ));
    assert!(!is_entry_path(dir, Utf8Path::new("/p/other/abc.toml")));
    assert!(!is_entry_path(
        dir,
        Utf8Path::new("/p/backlog/.config.toml")
    ));
    assert!(!is_entry_path(dir, dir));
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
    let probe = |cwd: &Utf8Path, command: &str| classify_bash(command, cwd, &dir).deny();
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
