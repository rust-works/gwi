//! Command-line surface tests: a golden snapshot of every command's help, and
//! smoke tests that run the real binary.
//!
//! The binary tests never touch the network or a browser: they run with an empty
//! `HOME`, no ambient Google credentials and the request log redirected into that
//! directory, and only exercise `--help`, `--version`, usage errors and the
//! "not configured" failure that precedes any API call.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::Path;
use std::process::{Command, Output};

use clap::CommandFactory;
use gwi::Cli;

/// Renders the long help of `cmd` and of every subcommand beneath it, depth first.
fn render_all(cmd: &mut clap::Command, out: &mut String) {
    render_all_help(cmd, out, true);
}

fn render_all_help(cmd: &mut clap::Command, out: &mut String, long: bool) {
    let heading = cmd
        .get_bin_name()
        .unwrap_or_else(|| cmd.get_name())
        .to_string();
    out.push_str(&format!("===== {heading} =====\n"));
    out.push_str(
        &if long {
            cmd.render_long_help()
        } else {
            cmd.render_help()
        }
        .to_string(),
    );
    out.push('\n');
    for sub in cmd.get_subcommands_mut() {
        if sub.get_name() != "help" {
            render_all_help(sub, out, long);
        }
    }
}

// Exercise the linked Windows stack reserve and a tighter 1 MiB budget on
// other platforms, where generated command-builder frames are smaller.
#[test]
fn command_tree_fits_the_startup_stack() {
    std::thread::Builder::new()
        .stack_size(if cfg!(windows) { 8 } else { 1 } * 1024 * 1024)
        .spawn(|| {
            for args in [vec!["gwi", "--help"], vec!["gwi", "log", "--limit", "0"]] {
                let _ = Cli::command().try_get_matches_from(args);
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn short_help_all_golden() {
    let mut root = Cli::command();
    root.build();
    let mut help = String::new();
    render_all_help(&mut root, &mut help, false);
    insta::assert_snapshot!("short_help_all_output", help);
}

#[test]
fn help_all_golden() {
    let mut root = Cli::command();
    root.build();
    let mut help = String::new();
    render_all(&mut root, &mut help);

    insta::assert_snapshot!("help_all_output", help);
}

/// Help is read in a terminal, where a markdown link such as
/// `[ADR-0066](../../docs/adrs/adr-0066.md)` is unreadable and cannot resolve:
/// doc comments that clap turns into help name ADRs in plain text.
#[test]
fn help_has_no_markdown_links() {
    let mut root = Cli::command();
    root.build();
    let mut help = String::new();
    render_all(&mut root, &mut help);

    let links: Vec<&str> = help.lines().filter(|line| line.contains("](")).collect();
    assert!(links.is_empty(), "markdown links in help: {links:#?}");
}

/// Every generated terminal help surface uses plain text, including summaries.
#[test]
fn short_and_long_help_have_no_markdown_delimiters() {
    fn check(cmd: &mut clap::Command) {
        for help in [cmd.render_help(), cmd.render_long_help()] {
            let text = help.to_string();
            assert!(
                !text.contains('`') && !text.contains("](") && !text.contains("**"),
                "Markdown in {} help: {text}",
                cmd.get_name()
            );
        }
        for sub in cmd.get_subcommands_mut() {
            check(sub);
        }
    }
    let mut root = Cli::command();
    root.build();
    check(&mut root);
}

/// Plain-text presentation preserves the examples and defaults in drive edit.
#[test]
fn edit_help_preserves_content_and_mime_hints() {
    let mut root = Cli::command();
    root.build();
    let edit = root
        .find_subcommand_mut("drive")
        .unwrap()
        .find_subcommand_mut("edit")
        .unwrap();
    for help in [edit.render_help(), edit.render_long_help()] {
        let text = help.to_string();
        for hint in [
            "drive search",
            "id segment",
            "- to read from stdin",
            "application/octet-stream",
            "files.update",
        ] {
            assert!(text.contains(hint), "Missing {hint:?}: {text}");
        }
    }
}

/// Force help explains overwrite scope before the user runs an import.
#[test]
fn import_force_help_explains_scope_and_lease_authority() {
    let mut root = Cli::command();
    root.build();
    let import = root.find_subcommand_mut("import").unwrap();
    let normalize = |text: String| text.split_whitespace().collect::<Vec<_>>().join(" ");
    for help in [import.render_help(), import.render_long_help()] {
        let text = normalize(help.to_string());
        assert!(
            text.contains(
                "Replace conflicting settings items and entire conflicting unreleased lease rows"
            ),
            "Missing overwrite scope: {text}"
        );
    }
    let text = normalize(import.render_long_help().to_string());
    for hint in [
        "individual conflicting items, not the entire settings file",
        "Without this flag, conflicts are reported and left unchanged",
        "replaces gwi's entire row with the source row",
        "version, modified_time, expiry, file binding, backup/restore metadata and unknown fields",
        "does not check which copy is current against Drive",
        "may restore write authority to a stale token",
        "Locally released leases are never revived",
        "When token and file ID match, source release propagation takes precedence",
        "preserves gwi's non-release fields, even with --force",
        "Preview with gwi import --dry-run first",
        "When switching tools after a write, release the old lease in omni-dev",
        "run gwi import to propagate its release when token and file ID match",
        "gwi drive lease release TOKEN",
        "acquire a fresh authorized lease with gwi drive lease acquire FILE_ID",
        "Releasing gwi's copy alone does not release omni-dev's copy",
    ] {
        assert!(text.contains(hint), "Missing {hint:?}: {text}");
    }
}

/// URL identifier hints are plain text in both terminal help formats.
#[test]
fn identifier_hints_have_no_markdown() {
    fn check(cmd: &mut clap::Command) -> usize {
        let mut hints = 0;
        for help in [cmd.render_help(), cmd.render_long_help()] {
            for line in help
                .to_string()
                .lines()
                .filter(|line| line.contains("/d/<ID>/"))
            {
                assert!(
                    !line.contains('`'),
                    "markdown in {} help: {line}",
                    cmd.get_name()
                );
                hints += 1;
            }
        }
        for sub in cmd.get_subcommands_mut() {
            hints += check(sub);
        }
        hints
    }

    let mut root = Cli::command();
    root.build();
    assert_eq!(
        check(&mut root),
        182,
        "91 identifier hints in both help formats"
    );
}

/// Imported issue references must name their repository in terminal help.
#[test]
fn help_has_no_bare_four_digit_issue_references() {
    fn check(cmd: &mut clap::Command, bare_issue: &regex::Regex) {
        for help in [cmd.render_help(), cmd.render_long_help()] {
            let help = help.to_string();
            let lines: Vec<&str> = help
                .lines()
                .filter(|line| bare_issue.is_match(line))
                .collect();
            assert!(
                lines.is_empty(),
                "bare issue references in {} help: {lines:#?}",
                cmd.get_name()
            );
        }
        for sub in cmd.get_subcommands_mut() {
            check(sub, bare_issue);
        }
    }

    let bare_issue = regex::Regex::new(r"(?:^|[^\w/-])#[0-9]{4}\b").unwrap();
    let mut root = Cli::command();
    root.build();
    check(&mut root, &bare_issue);
}

/// Runs the real `gwi` binary hermetically in `home`.
fn gwi(home: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gwi"));
    common::isolate(&mut command, home).args(args);
    command.output().expect("failed to run the gwi binary")
}

#[test]
fn pin_log_env_replaces_the_variables_a_developer_shell_exports() {
    let home = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_gwi"));
    command
        .env("GWI_LOG_FILE", "exported-log.jsonl")
        .env("GWI_AUDIT_LOG_FILE", "exported-audit.jsonl")
        .env("GWI_LOG_DISABLE", "0");
    common::pin_log_env(&mut command, home.path());
    for (name, expected) in [
        (
            "GWI_LOG_FILE",
            home.path().join("log.jsonl").into_os_string(),
        ),
        (
            "GWI_AUDIT_LOG_FILE",
            home.path().join("audit.jsonl").into_os_string(),
        ),
        ("GWI_LOG_DISABLE", std::ffi::OsString::from("1")),
    ] {
        let entry = command.get_envs().find(|(key, _)| *key == name);
        assert_eq!(
            entry,
            Some((std::ffi::OsStr::new(name), Some(expected.as_os_str()))),
            "{name}"
        );
    }
}

#[test]
fn scrub_ambient_env_removes_the_variables_a_developer_shell_exports() {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gwi"));
    command
        .env("GWI_LOG_MAX_SIZE", "1")
        .env("GWI_HTTP_READ_TIMEOUT_SECS", "1")
        .env("GWI_SECRET_COMMAND_TTL_SECS", "0")
        .env("GWI_DRIVE_LEASE_BIOMETRICS_ONLY", "1")
        .env("GWI_PROFILE", "exported")
        .env("GWI_HOME", "exported-home")
        .env("GWI_STATE_DIR", "exported-state")
        .env("DRIVE_API_URL", "http://127.0.0.1:1")
        .env("GMAIL_REFRESH_TOKEN_COMMAND", "echo exported");
    common::scrub_ambient_env(&mut command);
    for name in [
        "GWI_LOG_MAX_SIZE",
        "GWI_HTTP_READ_TIMEOUT_SECS",
        "GWI_SECRET_COMMAND_TTL_SECS",
        "GWI_DRIVE_LEASE_BIOMETRICS_ONLY",
        "GWI_PROFILE",
        "GWI_HOME",
        "GWI_STATE_DIR",
        "DRIVE_API_URL",
        "GMAIL_REFRESH_TOKEN_COMMAND",
    ] {
        let entry = command.get_envs().find(|(key, _)| *key == name);
        assert_eq!(entry, Some((std::ffi::OsStr::new(name), None)), "{name}");
    }
}

/// Production overrides must beat platform discovery, including a different HOME.
#[test]
fn application_directories_isolate_settings_and_default_state_paths() {
    let fixture = tempfile::tempdir().unwrap();
    let ambient = tempfile::tempdir().unwrap();
    let home = fixture.path();
    write_omni_dev_settings(home);
    write_omni_dev_ledger(home);
    let run = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_gwi"));
        common::isolate(&mut command, home)
            .env("HOME", ambient.path())
            .env("USERPROFILE", ambient.path())
            .env("APPDATA", ambient.path())
            .env("LOCALAPPDATA", ambient.path())
            // Exercise production defaults rather than the log-path overrides.
            .env_remove("GWI_LOG_FILE")
            .env_remove("GWI_AUDIT_LOG_FILE")
            .env("GWI_LOG_DISABLE", "0")
            .args(args)
            .output()
            .unwrap()
    };
    let imported = run(&["import"]);
    assert!(imported.status.success(), "{imported:?}");
    assert!(home.join(".gwi/settings.json").is_file());
    let listed = run(&["gmail", "account", "list"]);
    assert!(listed.status.success(), "{listed:?}");
    assert!(String::from_utf8_lossy(&listed.stdout).contains("work"));
    let state = home.join("state/gwi");
    assert!(state.join("lease-ledger.jsonl").is_file());
    assert!(state.join("log.jsonl").is_file());
    // Import is not audited; releasing the imported lease writes a real audit event.
    let released = run(&["drive", "lease", "release", "lease-live"]);
    assert!(released.status.success(), "{released:?}");
    assert!(state.join("audit.jsonl").is_file());
    for args in [
        &["log", "-o", "json"][..],
        &["log", "--audit", "-o", "json"],
    ] {
        let output = run(args);
        assert!(output.status.success(), "{output:?}");
        assert!(!output.stdout.is_empty(), "{args:?}: {output:?}");
    }
    assert_eq!(std::fs::read_dir(ambient.path()).unwrap().count(), 0);
}

#[test]
fn binary_help_and_version_succeed() {
    let home = tempfile::tempdir().unwrap();

    let help = gwi(home.path(), &["--help"]);
    assert!(help.status.success());
    let stdout = String::from_utf8_lossy(&help.stdout);
    assert!(stdout.contains("Google Workspace Interface"), "{stdout}");
    assert!(stdout.contains("gmail"), "{stdout}");

    let version = gwi(home.path(), &["--version"]);
    assert!(version.status.success());
    assert!(String::from_utf8_lossy(&version.stdout).starts_with("gwi "));
}

#[test]
fn binary_rejects_a_missing_or_unknown_command() {
    let home = tempfile::tempdir().unwrap();

    for args in [&[][..], &["no-such-command"], &["gmail", "no-such-command"]] {
        let output = gwi(home.path(), args);
        assert!(!output.status.success(), "{args:?} should fail");
        assert_eq!(output.status.code(), Some(2), "{args:?} is a usage error");
    }
}

#[test]
fn binary_reports_unconfigured_credentials_before_any_api_call() {
    let home = tempfile::tempdir().unwrap();

    let output = gwi(home.path(), &["gmail", "auth", "status"]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("not configured"), "{stderr}");
}

#[test]
fn binary_rejects_an_unknown_profile_before_dispatch() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join(".gwi")).unwrap();
    std::fs::write(
        home.path().join(".gwi").join("settings.json"),
        r#"{"profiles":{"work":{"env":{}}}}"#,
    )
    .unwrap();

    let output = gwi(
        home.path(),
        &["--profile", "wrok", "gmail", "auth", "status"],
    );

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("wrok") && stderr.contains("work"),
        "{stderr}"
    );
}

/// A legacy `OMNI_DEV_*` export is reported once on stderr, never on stdout, and never used.
#[test]
fn binary_warns_once_on_stderr_about_a_legacy_omni_dev_variable() {
    let home = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_gwi"));
        common::isolate(&mut command, home.path())
            .env("OMNI_DEV_DRIVE_LEASE_BIOMETRICS_ONLY", "SENTINEL-legacy")
            .args(args)
            .output()
            .unwrap()
    };

    // `--version` and `--help` exit inside clap, so the warning has to come before parsing.
    for args in [&["--version"][..], &["--help"], &["no-such-command"]] {
        let output = run(args);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            stderr
                .matches("OMNI_DEV_DRIVE_LEASE_BIOMETRICS_ONLY")
                .count(),
            1,
            "{args:?}: {stderr}"
        );
        assert!(!stdout.contains("OMNI_DEV"), "{args:?}: {stdout}");
    }

    for args in [
        &["gmail", "auth", "status"][..],
        &["drive", "lease", "prune"],
        &["import", "--dry-run"],
        &["log", "-o", "json"],
    ] {
        let output = run(args);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            stderr
                .matches("OMNI_DEV_DRIVE_LEASE_BIOMETRICS_ONLY")
                .count(),
            1,
            "{args:?}: {stderr}"
        );
        assert!(
            stderr.contains("GWI_DRIVE_LEASE_BIOMETRICS_ONLY") && stderr.contains("NOT in effect"),
            "{args:?}: {stderr}"
        );
        assert!(!stderr.contains("SENTINEL"), "{args:?}: {stderr}");
        assert!(!stdout.contains("OMNI_DEV"), "{args:?}: {stdout}");
    }
}

#[test]
fn binary_does_not_warn_without_a_legacy_omni_dev_variable() {
    let home = tempfile::tempdir().unwrap();
    let output = gwi(home.path(), &["gmail", "auth", "status"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("OMNI_DEV"), "{stderr}");
}

/// A fixture settings file shaped like omni-dev's, holding one Gmail account.
fn write_omni_dev_settings(home: &Path) {
    let dir = home.join(".omni-dev");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("settings.json"),
        r#"{"env":{"ATLASSIAN_API_TOKEN":"not-google"},
            "gmail":{"default_account":"work","accounts":{"work":{
                "client_id":"fixture-id","refresh_token":"fixture-token-value",
                "scope":"gmail.readonly"}}}}"#,
    )
    .unwrap();
}

#[test]
fn import_brings_an_omni_dev_account_across_without_touching_the_source() {
    let home = tempfile::tempdir().unwrap();
    write_omni_dev_settings(home.path());
    let source = home.path().join(".omni-dev").join("settings.json");
    let source_before = std::fs::read(&source).unwrap();
    let list = |home: &Path| gwi(home, &["gmail", "account", "list"]);

    // gwi cannot see omni-dev's accounts on its own.
    assert!(!String::from_utf8_lossy(&list(home.path()).stdout).contains("work"));

    // A dry run reports the plan and writes nothing, not even the directory.
    let dry = gwi(home.path(), &["import", "--dry-run"]);
    assert!(dry.status.success());
    assert!(String::from_utf8_lossy(&dry.stdout).contains("Dry run, nothing written"));
    assert!(!home.path().join(".gwi").exists());

    let imported = gwi(home.path(), &["import"]);
    assert!(imported.status.success());
    let report = String::from_utf8_lossy(&imported.stdout);
    assert!(
        report.contains("added       gmail.accounts.work"),
        "{report}"
    );
    assert!(!report.contains("fixture-token-value"), "{report}");
    assert!(
        !String::from_utf8_lossy(&imported.stderr).contains("fixture-token-value"),
        "secrets must not appear on stderr either"
    );

    // Now gwi lists the account, as the default.
    let listed = String::from_utf8_lossy(&list(home.path()).stdout).into_owned();
    assert!(
        listed.contains("work") && listed.contains("gmail.readonly"),
        "{listed}"
    );

    // A second import is a no-op, and omni-dev's file never changed.
    let again = gwi(home.path(), &["import"]);
    assert!(again.status.success());
    assert!(String::from_utf8_lossy(&again.stdout).contains("0 added, 0 overwritten, 2 unchanged"));
    assert_eq!(std::fs::read(&source).unwrap(), source_before);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(home.path().join(".gwi").join("settings.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn import_fails_on_a_conflict_until_forced() {
    let home = tempfile::tempdir().unwrap();
    write_omni_dev_settings(home.path());
    std::fs::create_dir_all(home.path().join(".gwi")).unwrap();
    let target = home.path().join(".gwi").join("settings.json");
    std::fs::write(
        &target,
        r#"{"gmail":{"accounts":{"work":{"client_id":"already-in-gwi"}}}}"#,
    )
    .unwrap();

    let refused = gwi(home.path(), &["import"]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("--force"));
    assert!(std::fs::read_to_string(&target)
        .unwrap()
        .contains("already-in-gwi"));

    let forced = gwi(home.path(), &["import", "--force"]);
    assert!(forced.status.success());
    assert!(std::fs::read_to_string(&target)
        .unwrap()
        .contains("fixture-id"));
}

#[test]
fn import_dry_run_exits_zero_on_a_settings_conflict() {
    let home = tempfile::tempdir().unwrap();
    write_omni_dev_settings(home.path());
    std::fs::create_dir_all(home.path().join(".gwi")).unwrap();
    let target = home.path().join(".gwi").join("settings.json");
    let existing = r#"{"gmail":{"accounts":{"work":{"client_id":"already-in-gwi"}}}}"#;
    std::fs::write(&target, existing).unwrap();

    let preview = gwi(home.path(), &["import", "--dry-run"]);
    assert!(preview.status.success(), "{preview:?}");
    let stdout = String::from_utf8_lossy(&preview.stdout);
    assert!(
        stdout.contains("conflict    gmail.accounts.work"),
        "{stdout}"
    );
    assert!(stdout.contains("1 conflict(s)"), "{stdout}");
    assert_eq!(
        stdout.matches("this dry run succeeds").count(),
        1,
        "{stdout}"
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), existing);

    assert_eq!(gwi(home.path(), &["import"]).status.code(), Some(1));
}

#[test]
fn import_dry_run_exits_zero_on_a_ledger_conflict() {
    let home = tempfile::tempdir().unwrap();
    write_omni_dev_settings(home.path());
    let elsewhere = home.path().join("elsewhere.jsonl");
    let row = r#"{"token":"t1","file_id":"f","version":"1","backup":{"kind":"drive_copy","file_id":"c"},"acquired_at":"2020-01-01T00:00:00Z","expires_at":"2020-01-01T00:15:00Z"}"#;
    std::fs::write(&elsewhere, row).unwrap();
    let source_ledger = elsewhere.to_str().unwrap();
    assert!(
        gwi(home.path(), &["import", "--source-ledger", source_ledger])
            .status
            .success()
    );
    std::fs::write(&elsewhere, row.replace("\"1\"", "\"2\"")).unwrap();
    let target = state_dir(home.path())
        .join("gwi")
        .join("lease-ledger.jsonl");
    let before = std::fs::read(&target).unwrap();

    let preview = gwi(
        home.path(),
        &["import", "--dry-run", "--source-ledger", source_ledger],
    );
    assert!(preview.status.success(), "{preview:?}");
    let stdout = String::from_utf8_lossy(&preview.stdout);
    assert!(stdout.contains("conflict    lease t1"), "{stdout}");
    assert_eq!(
        stdout.matches("this dry run succeeds").count(),
        1,
        "{stdout}"
    );
    assert_eq!(std::fs::read(&target).unwrap(), before);

    let real = gwi(home.path(), &["import", "--source-ledger", source_ledger]);
    assert_eq!(real.status.code(), Some(1));
}

/// State base pinned by the subprocess fixture on every platform.
fn state_dir(home: &Path) -> std::path::PathBuf {
    home.join("state")
}

/// A fixture omni-dev lease ledger holding one live and one expired lease.
fn write_omni_dev_ledger(home: &Path) -> std::path::PathBuf {
    let path = state_dir(home).join("omni-dev").join("lease-ledger.jsonl");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let row = |token: &str, expires_at: &str| {
        format!(
            r#"{{"token":"{token}","file_id":"file-1","version":"4","backup":{{"kind":"drive_copy","file_id":"copy-1"}},"acquired_at":"2020-01-01T00:00:00Z","expires_at":"{expires_at}"}}"#
        )
    };
    std::fs::write(
        &path,
        format!(
            "{}\n{}\n",
            row("lease-expired", "2020-01-01T00:15:00Z"),
            row("lease-live", "2999-01-01T00:00:00Z")
        ),
    )
    .unwrap();
    path
}

#[test]
fn import_carries_the_lease_ledger_across_and_a_second_run_changes_nothing() {
    let home = tempfile::tempdir().unwrap();
    write_omni_dev_settings(home.path());
    let source = write_omni_dev_ledger(home.path());
    let source_before = std::fs::read(&source).unwrap();
    let target = state_dir(home.path())
        .join("gwi")
        .join("lease-ledger.jsonl");

    // A dry run reports the leases and writes nothing.
    let dry = gwi(home.path(), &["import", "--dry-run"]);
    assert!(dry.status.success());
    assert!(String::from_utf8_lossy(&dry.stdout).contains("lease lease-live"));
    assert!(!target.exists());

    let imported = gwi(home.path(), &["import"]);
    assert!(imported.status.success());
    let report = String::from_utf8_lossy(&imported.stdout);
    assert!(report.contains("added       lease lease-live"), "{report}");
    assert!(
        report.contains("added       lease lease-expired"),
        "{report}"
    );
    assert!(report.contains("warning: 1 live lease(s)"), "{report}");
    let copied = std::fs::read_to_string(&target).unwrap();
    assert!(copied.contains("lease-live") && copied.contains("lease-expired"));

    let ledger_after_first = std::fs::read(&target).unwrap();
    let again = gwi(home.path(), &["import"]);
    assert!(again.status.success());
    assert!(String::from_utf8_lossy(&again.stdout)
        .contains("0 added, 0 overwritten, 0 released, 2 unchanged, 0 conflict(s)"));
    assert_eq!(std::fs::read(&target).unwrap(), ledger_after_first);
    assert_eq!(std::fs::read(&source).unwrap(), source_before);
}

#[test]
fn import_preserves_private_number_objects_and_ignores_json_formatting() {
    let values = r#"[{"$serde_json::private::Number":"123"},{"$serde_json::private::Number":"not-a-number"},{"$serde_json::private::Number":"123","other":"keep"}]"#;
    for backup in [
        r#"{"kind":"bytes","path":"backup.bin","sha256":"abc","size":42}"#,
        r#"{"kind":"drive_copy","file_id":"backup-copy"}"#,
    ] {
        let home = tempfile::tempdir().unwrap();
        write_omni_dev_settings(home.path());
        let source = write_omni_dev_ledger(home.path());
        let target = state_dir(home.path())
            .join("gwi")
            .join("lease-ledger.jsonl");
        let backup = format!(
            "{},\"future\":{{\"nested\":{values}}}}}",
            backup.strip_suffix('}').unwrap()
        );
        let text = format!(
            r#"{{"token":"private-key","file_id":"f1","version":"1","backup":{backup},"acquired_at":"2026-01-01T00:00:00Z","expires_at":"2026-01-02T00:00:00Z","future":{values}}}"#
        );
        std::fs::write(&source, &text).unwrap();
        let first = gwi(home.path(), &["import"]);
        assert!(
            first.status.success(),
            "{}",
            String::from_utf8_lossy(&first.stderr)
        );
        let saved = std::fs::read_to_string(&target).unwrap();
        assert!(saved.contains(values), "{saved}");
        assert!(saved.contains(&backup), "{saved}");
        assert_eq!(std::fs::read_to_string(&source).unwrap(), text);

        // Whitespace, escaped strings and member order are semantically insignificant.
        let formatted = text
            .replace("\"other\":\"keep\"", "\"other\":\"k\\u0065ep\"")
            .replace(
                r#"{"$serde_json::private::Number":"123","other":"k\u0065ep"}"#,
                r#"{ "other":"keep", "$serde_json::private::Number":"123" }"#,
            )
            .replace(r#""not-a-number""#, r#""not-a-\u006eumber""#)
            .replace("[{", "[ {");
        std::fs::write(&source, &formatted).unwrap();
        let again = gwi(home.path(), &["import"]);
        assert!(
            again.status.success(),
            "{}",
            String::from_utf8_lossy(&again.stderr)
        );
        assert!(String::from_utf8_lossy(&again.stdout).contains("1 unchanged, 0 conflict(s)"));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), saved);
        assert_eq!(std::fs::read_to_string(&source).unwrap(), formatted);

        let changed = text.replace("not-a-number", "changed");
        std::fs::write(&source, &changed).unwrap();
        let conflict = gwi(home.path(), &["import"]);
        assert!(!conflict.status.success());
        assert!(String::from_utf8_lossy(&conflict.stdout).contains("1 conflict(s)"));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), saved);
        let forced = gwi(home.path(), &["import", "--force"]);
        assert!(
            forced.status.success(),
            "{}",
            String::from_utf8_lossy(&forced.stderr)
        );
        assert!(String::from_utf8_lossy(&forced.stdout).contains("1 overwritten"));
        let forced = std::fs::read_to_string(&target).unwrap();
        assert!(
            forced.contains(&values.replace("not-a-number", "changed")),
            "{forced}"
        );
        assert_eq!(std::fs::read_to_string(&source).unwrap(), changed);
    }
}

#[test]
fn import_after_a_source_write_without_release_reports_freshness_conflict() {
    let home = tempfile::tempdir().unwrap();
    write_omni_dev_settings(home.path());
    let source = write_omni_dev_ledger(home.path());
    assert!(gwi(home.path(), &["import"]).status.success());
    let target = state_dir(home.path())
        .join("gwi")
        .join("lease-ledger.jsonl");
    let before = std::fs::read(&target).unwrap();
    let written = std::fs::read_to_string(&source)
        .unwrap()
        .lines()
        .map(|line| {
            let mut row: serde_json::Value = serde_json::from_str(line).unwrap();
            if row["token"] == "lease-live" {
                row["version"] = serde_json::json!("5");
                row["modified_time"] = serde_json::json!("2026-10-09T00:00:00Z");
            }
            row.to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&source, &written).unwrap();

    for dry_run in [false, true] {
        let args = if dry_run {
            vec!["import", "--dry-run"]
        } else {
            vec!["import"]
        };
        let output = gwi(home.path(), &args);
        assert_eq!(
            output.status.code(),
            Some(i32::from(!dry_run)),
            "{output:?}"
        );
        let report = String::from_utf8_lossy(&output.stdout);
        assert!(report.contains("conflict    lease lease-live"), "{report}");
        assert!(
            report.contains("unreleased copies differ only in freshness"),
            "{report}"
        );
        assert!(report.contains("omni-dev may have written"), "{report}");
        assert!(
            report.contains("--force replaces the entire row"),
            "{report}"
        );
        assert!(report.contains("backup/restore metadata"), "{report}");
        assert!(report.contains("may restore write authority"), "{report}");
        assert!(report.contains("gwi drive lease release"), "{report}");
        assert!(report.contains("gwi drive lease acquire"), "{report}");
        assert!(
            report.contains("0 added, 0 overwritten, 0 released, 1 unchanged, 1 conflict(s)"),
            "{report}"
        );
        if !dry_run {
            assert!(String::from_utf8_lossy(&output.stderr).contains("release the old lease"));
        }
        assert_eq!(std::fs::read(&target).unwrap(), before);
        assert_eq!(std::fs::read_to_string(&source).unwrap(), written);
    }
}

#[test]
fn import_propagates_a_release_made_in_omni_dev_after_the_import() {
    let home = tempfile::tempdir().unwrap();
    write_omni_dev_settings(home.path());
    let source = write_omni_dev_ledger(home.path());
    let target = state_dir(home.path())
        .join("gwi")
        .join("lease-ledger.jsonl");
    assert!(gwi(home.path(), &["import"]).status.success());
    assert!(!std::fs::read_to_string(&target)
        .unwrap()
        .contains("released_at"));

    // omni-dev writes under the live lease, then releases it after the import.
    let released = std::fs::read_to_string(&source)
        .unwrap()
        .lines()
        .map(|line| {
            let mut row: serde_json::Value = serde_json::from_str(line).unwrap();
            if row["token"] == "lease-live" {
                row["version"] = serde_json::json!("5");
                row["modified_time"] = serde_json::json!("2026-10-01T00:00:00Z");
                row["released_at"] = serde_json::json!("2026-10-01T00:00:00Z");
            }
            row.to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&source, &released).unwrap();

    let again = gwi(home.path(), &["import"]);
    assert!(again.status.success());
    let report = String::from_utf8_lossy(&again.stdout);
    assert!(report.contains("released    lease lease-live"), "{report}");
    assert!(
        report.contains("0 added, 0 overwritten, 1 released, 1 unchanged, 0 conflict(s)"),
        "{report}"
    );
    assert!(std::fs::read_to_string(&target)
        .unwrap()
        .contains("2026-10-01T00:00:00Z"));

    let target_rows = std::fs::read_to_string(&target).unwrap();
    for line in target_rows.lines() {
        let row: serde_json::Value = serde_json::from_str(line).unwrap();
        assert_eq!(row["version"], "4");
        assert!(row.get("modified_time").is_none());
    }
    let ledger_after_release = std::fs::read(&target).unwrap();
    let third = gwi(home.path(), &["import"]);
    assert!(third.status.success());
    assert!(String::from_utf8_lossy(&third.stdout)
        .contains("0 added, 0 overwritten, 0 released, 2 unchanged, 0 conflict(s)"));
    assert_eq!(std::fs::read(&target).unwrap(), ledger_after_release);
    assert_eq!(std::fs::read_to_string(&source).unwrap(), released);
}

#[test]
fn import_reads_the_ledger_from_source_ledger_and_fails_on_a_ledger_conflict() {
    let home = tempfile::tempdir().unwrap();
    write_omni_dev_settings(home.path());
    let elsewhere = home.path().join("elsewhere.jsonl");
    std::fs::write(
        &elsewhere,
        r#"{"token":"t1","file_id":"f","version":"1","backup":{"kind":"drive_copy","file_id":"c"},"acquired_at":"2020-01-01T00:00:00Z","expires_at":"2020-01-01T00:15:00Z"}"#,
    )
    .unwrap();
    let source_ledger = elsewhere.to_str().unwrap();
    let target = state_dir(home.path())
        .join("gwi")
        .join("lease-ledger.jsonl");

    assert!(
        gwi(home.path(), &["import", "--source-ledger", source_ledger])
            .status
            .success()
    );
    std::fs::write(
        &elsewhere,
        std::fs::read_to_string(&elsewhere)
            .unwrap()
            .replace("\"1\"", "\"2\""),
    )
    .unwrap();

    let refused = gwi(home.path(), &["import", "--source-ledger", source_ledger]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("--force"));
    assert!(std::fs::read_to_string(&target).unwrap().contains("\"1\""));

    let forced = gwi(
        home.path(),
        &["import", "--source-ledger", source_ledger, "--force"],
    );
    assert!(forced.status.success());
    assert!(std::fs::read_to_string(&target).unwrap().contains("\"2\""));
}

#[test]
fn import_without_a_source_file_says_how_to_find_one() {
    let home = tempfile::tempdir().unwrap();

    let output = gwi(home.path(), &["import"]);

    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--source"));
}

/// A request-log line: an HTTP record and a Drive mutation, both well in the past.
const HTTP_LINE: &str = r#"{"id":"rec-1","invocation_id":"inv-1","kind":"http","timestamp":"2020-01-01T00:00:00.000Z","service":"gmail","method":"GET","status_code":200,"url":"https://gmail.googleapis.com/gmail/v1/users/me/messages"}"#;
const DRIVE_MUTATION_LINE: &str = r#"{"id":"rec-2","invocation_id":"inv-2","kind":"drivemutation","timestamp":"2020-01-01T00:00:01.000Z","command":["drive","move"],"service":"drive","context":{"file_id":"f1","file_name":"report.pdf","status":"blocked"}}"#;
/// An audit-log line.
const AUDIT_LINE: &str = r#"{"id":"rec-3","invocation_id":"inv-2","kind":"audit","timestamp":"2020-01-01T00:00:02.000Z","command":["drive","lease-acquire"],"context":{"integration":"drive","lease_id":"lease-1","verdict":"acquired"}}"#;

fn write_logs(home: &Path) {
    std::fs::write(
        home.join("log.jsonl"),
        format!("{HTTP_LINE}\n{DRIVE_MUTATION_LINE}\n"),
    )
    .unwrap();
    std::fs::write(home.join("audit.jsonl"), format!("{AUDIT_LINE}\n")).unwrap();
}

#[test]
fn log_warns_once_when_request_log_resolves_to_audit_log() {
    let home = tempfile::tempdir().unwrap();
    let audit = home.path().join("audit.jsonl");
    let contents = format!("{AUDIT_LINE}\n");
    std::fs::write(&audit, &contents).unwrap();

    // Each child resolves the path for the command and again for its invocation record.
    // A fresh process must emit its own warning rather than suppressing it globally.
    for _ in 0..2 {
        let mut command = Command::new(env!("CARGO_BIN_EXE_gwi"));
        let output = common::isolate(&mut command, home.path())
            .arg("log")
            .env("HOME", home.path())
            .env("GWI_LOG_FILE", &audit)
            .env("GWI_AUDIT_LOG_FILE", &audit)
            .env("GWI_LOG_DISABLE", "0")
            .env("RUST_LOG", "warn")
            .output()
            .unwrap();

        assert_eq!(output.status.code(), Some(1));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            stderr
                .matches("GWI_LOG_FILE resolves to the audit log")
                .count(),
            1,
            "{stderr}"
        );
        assert!(
            stderr.contains("refusing to use it as the request log path"),
            "{stderr}"
        );
        assert!(
            stderr.contains("could not resolve the log file path"),
            "{stderr}"
        );
        assert!(output.stdout.is_empty());
        assert_eq!(std::fs::read_to_string(&audit).unwrap(), contents);
    }
}

#[test]
fn log_reads_the_request_log_and_audit_reads_the_audit_log() {
    let home = tempfile::tempdir().unwrap();
    write_logs(home.path());

    let requests = gwi(home.path(), &["log", "-o", "json"]);
    assert!(requests.status.success());
    let stdout = String::from_utf8_lossy(&requests.stdout);
    assert_eq!(stdout, format!("{HTTP_LINE}\n{DRIVE_MUTATION_LINE}\n"));

    let audit = gwi(home.path(), &["log", "--audit", "-o", "json"]);
    assert!(audit.status.success());
    let stdout = String::from_utf8_lossy(&audit.stdout);
    assert_eq!(stdout, format!("{AUDIT_LINE}\n"));
}

#[test]
fn log_rotated_searches_backups_in_numeric_order_with_one_limit() {
    let home = tempfile::tempdir().unwrap();
    for (suffix, line) in [
        (".10", HTTP_LINE),
        (".2", DRIVE_MUTATION_LINE),
        (".1", AUDIT_LINE),
        ("", HTTP_LINE),
    ] {
        std::fs::write(
            home.path().join(format!("log.jsonl{suffix}")),
            format!("{line}\n"),
        )
        .unwrap();
    }
    // These are not files named by the rotation writer.
    for suffix in [".0", ".01", ".-1", ".tmp", ".2.tmp", ".4294967296"] {
        std::fs::write(home.path().join(format!("log.jsonl{suffix}")), "bad\n").unwrap();
    }
    std::fs::create_dir(home.path().join("log.jsonl.3")).unwrap();
    let default = gwi(home.path(), &["log", "-o", "json"]);
    assert!(default.status.success());
    assert_eq!(default.stdout, format!("{HTTP_LINE}\n").as_bytes());
    let all = gwi(home.path(), &["log", "--rotated", "-o", "json"]);
    assert!(all.status.success(), "{all:?}");
    assert_eq!(
        all.stdout,
        format!("{HTTP_LINE}\n{DRIVE_MUTATION_LINE}\n{AUDIT_LINE}\n{HTTP_LINE}\n").as_bytes()
    );
    assert!(all.stderr.is_empty(), "{all:?}");
    let recent = gwi(home.path(), &["log", "--rotated", "-o", "json", "-n", "3"]);
    assert!(recent.status.success());
    assert_eq!(
        recent.stdout,
        format!("{DRIVE_MUTATION_LINE}\n{AUDIT_LINE}\n{HTTP_LINE}\n").as_bytes()
    );
    let filtered = gwi(
        home.path(),
        &[
            "log",
            "--rotated",
            "-o",
            "json",
            "--query",
            "kind:drivemutation",
            "--query",
            "file_id:f1",
            "--status",
            "blocked",
            "-n",
            "1",
        ],
    );
    assert!(filtered.status.success());
    assert_eq!(
        filtered.stdout,
        format!("{DRIVE_MUTATION_LINE}\n").as_bytes()
    );
    // Observations include archives, so their fields/statuses produce no typo warnings.
    assert!(filtered.stderr.is_empty(), "{filtered:?}");
    let zero = gwi(home.path(), &["log", "--rotated", "-n", "0"]);
    assert!(zero.status.success());
    assert!(zero.stdout.is_empty());
    let audit = gwi(home.path(), &["log", "--rotated", "--audit"]);
    assert_eq!(audit.status.code(), Some(2));
}

#[test]
fn log_rotated_finds_archived_records_without_a_live_file_and_warns_per_file() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join("log.jsonl.2"),
        format!("bad\n{DRIVE_MUTATION_LINE}\n"),
    )
    .unwrap();
    // An archived final record is read even without a terminating newline.
    std::fs::write(home.path().join("log.jsonl.1"), HTTP_LINE).unwrap();
    let default = gwi(home.path(), &["log", "-o", "json"]);
    assert!(default.status.success());
    assert!(default.stdout.is_empty());
    let archived = gwi(
        home.path(),
        &["log", "--rotated", "-o", "json", "--status", "blocked"],
    );
    assert!(archived.status.success());
    assert_eq!(
        archived.stdout,
        format!("{DRIVE_MUTATION_LINE}\n").as_bytes()
    );
    let warning = String::from_utf8_lossy(&archived.stderr);
    assert!(warning.contains("1 unparseable line"), "{warning}");
    assert!(warning.contains("log.jsonl.2"), "{warning}");
    assert!(!warning.contains("no drivemutation"), "{warning}");
    let both = gwi(home.path(), &["log", "--rotated", "-o", "json"]);
    assert!(both.status.success());
    assert_eq!(
        both.stdout,
        format!("{DRIVE_MUTATION_LINE}\n{HTTP_LINE}\n").as_bytes()
    );
}

#[test]
fn log_query_selects_drive_mutations() {
    let home = tempfile::tempdir().unwrap();
    write_logs(home.path());

    let output = gwi(home.path(), &["log", "--query", "kind:drivemutation"]);

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    assert!(stdout.contains("drive move"), "{stdout}");
    assert!(stdout.contains("report.pdf"), "{stdout}");
}

#[test]
fn log_query_warns_on_a_field_no_record_has_but_still_exits_zero() {
    let home = tempfile::tempdir().unwrap();
    write_logs(home.path());

    let typo = gwi(home.path(), &["log", "--query", "servce:drive"]);
    assert!(typo.status.success());
    assert_eq!(typo.stdout, b"");
    let stderr = String::from_utf8_lossy(&typo.stderr);
    assert!(stderr.contains("`servce`"), "{stderr}");
    assert!(stderr.contains("Did you mean `service`?"), "{stderr}");

    // A real context key, a built-in field and a quoted literal stay quiet.
    for query in ["file_id:f1", "service:drive", "\"12:34:56\""] {
        let output = gwi(home.path(), &["log", "--query", query]);
        assert!(output.status.success(), "{query}");
        assert_eq!(output.stderr, b"", "{query}");
    }
}

#[test]
fn log_recovers_a_record_after_a_partial_prefix() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join("log.jsonl"),
        format!("{{partial{DRIVE_MUTATION_LINE}\n"),
    )
    .unwrap();
    let output = gwi(home.path(), &["log", "-o", "json"]);
    assert!(output.status.success());
    assert_eq!(output.stdout, format!("{DRIVE_MUTATION_LINE}\n").as_bytes());
    assert!(output.stderr.is_empty());
}

/// Probe-only configuration, resolved once at the selected test boundary.
#[derive(Default)]
struct FollowProbe {
    directory: Option<std::path::PathBuf>,
    reader_delay: std::time::Duration,
}

impl FollowProbe {
    fn from_env() -> anyhow::Result<Self> {
        let directory = std::env::var_os("GWI_FOLLOW_PROBE_DIR").map(std::path::PathBuf::from);
        let delay = std::env::var("GWI_FOLLOW_PROBE_DELAY")
            .ok()
            .map(|value| value.parse::<f64>())
            .transpose()?;
        let seconds = delay.unwrap_or(0.0);
        anyhow::ensure!(
            seconds.is_finite() && (0.0..=8.0).contains(&seconds),
            "Probe reader delay must be finite and between zero and eight seconds"
        );
        anyhow::ensure!(
            directory.is_some() || seconds == 0.0,
            "Probe reader delay requires a diagnostic directory"
        );
        Ok(Self {
            directory,
            reader_delay: std::time::Duration::from_secs_f64(seconds),
        })
    }
}

fn follow_probe_timestamp() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
}

/// Atomic snapshots let the supervisor observe a pending receive without a handshake.
/// Diagnostics are best effort: a sink failure must not bypass follower cleanup.
fn publish_follow_probe(directory: Option<&Path>, pid: u32, state: &serde_json::Value) {
    let Some(directory) = directory else { return };
    let result = (|| {
        let temporary = directory.join(format!("follower-{pid}.tmp"));
        std::fs::write(&temporary, serde_json::to_vec_pretty(state)?)?;
        std::fs::rename(temporary, directory.join(format!("follower-{pid}.json")))?;
        Ok::<_, anyhow::Error>(())
    })();
    if let Err(error) = result {
        eprintln!("Follow probe diagnostic write failed for pid={pid}: {error:#}");
    }
}

/// Copies the follower's `main`-entry milestone into the snapshot once it exists.
///
/// Absent until the follower reaches `main`: a snapshot taken while the initial
/// receive is pending therefore shows whether the delay is still before `main`.
/// An unreadable or malformed file is reported as such, never guessed at.
fn read_main_milestone(milestone: Option<&Path>, state: &mut serde_json::Value) {
    let Some(milestone) = milestone else { return };
    match std::fs::read_to_string(milestone) {
        Ok(text) => {
            state["main_milestone"] = serde_json::from_str(&text).unwrap_or_else(
                |error| serde_json::json!({"unparseable": error.to_string(), "text": text}),
            );
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            state["main_milestone"] = serde_json::json!({"unreadable": error.to_string()});
        }
    }
}

type FollowEvent = (std::time::Duration, std::io::Result<String>);

/// Reads both pipes independently and preserves I/O failures and event timestamps.
fn log_follow_reader(
    pipe: impl std::io::Read + Send + 'static,
    started: std::time::Instant,
    gate: Option<std::sync::mpsc::Receiver<()>>,
    delay: std::time::Duration,
) -> (
    std::sync::mpsc::Receiver<FollowEvent>,
    std::thread::JoinHandle<usize>,
) {
    use std::io::{BufRead, BufReader};

    let (sender, receiver) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        if let Some(gate) = gate {
            gate.recv().unwrap();
        }
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
        let mut count = 0;
        for line in BufReader::new(pipe).lines() {
            let failed = line.is_err();
            count += 1;
            if sender.send((started.elapsed(), line)).is_err() || failed {
                break;
            }
        }
        count
    });
    (receiver, reader)
}

fn check_log_follow_recovery(
    path: &Path,
    split_append: bool,
    receive_timeout: std::time::Duration,
    hold_stdout: bool,
    probe: &FollowProbe,
) -> anyhow::Result<()> {
    use std::io::Write;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    use anyhow::Context;

    // Longer than a follow poll: exercise a line left incomplete across polls.
    const PARTIAL_WAIT: Duration = Duration::from_millis(500);

    // The follower writes a timestamp on entering `main` (#309), so the probe can
    // separate exec/loader delay from everything after it. Only with a sink.
    let milestone = probe.directory.as_ref().map(|directory| {
        directory.join(format!(
            "main-{}.json",
            if split_append { "split" } else { "immediate" }
        ))
    });
    let started = Instant::now();
    let mut command = Command::new(env!("CARGO_BIN_EXE_gwi"));
    common::isolate(&mut command, path.parent().unwrap())
        .args(["log", "--follow", "-o", "json"])
        .env("GWI_LOG_FILE", path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(milestone) = &milestone {
        command.env("GWI_STARTUP_MILESTONE_FILE", milestone);
    }
    let spawn_requested = follow_probe_timestamp();
    let mut child = command.spawn()?;
    let pid = child.id();
    // A held reader makes the timeout regression independent of child startup speed.
    let (release_stdout, stdout_gate) = std::sync::mpsc::channel();
    let (out_rx, out_reader) = log_follow_reader(
        child.stdout.take().unwrap(),
        started,
        hold_stdout.then_some(stdout_gate),
        probe.reader_delay,
    );
    let (err_rx, err_reader) =
        log_follow_reader(child.stderr.take().unwrap(), started, None, Duration::ZERO);
    let mut state = serde_json::json!({
        "pid": pid, "harness_pid": std::process::id(), "split_append": split_append,
        "spawn_requested_unix_seconds": spawn_requested,
        "spawned_unix_seconds": follow_probe_timestamp(),
        "synthetic_reader_delay_seconds": probe.reader_delay.as_secs_f64(),
        "events": [], "receive_ended_by_phase": {},
    });
    let mut events = Vec::new();
    let mut receive = |receiver: &std::sync::mpsc::Receiver<FollowEvent>, phase, expected: &str| {
        let receive_deadline = Instant::now() + receive_timeout;
        state["phase"] = serde_json::json!(phase);
        state["status"] = serde_json::json!("waiting");
        state["receive_started_unix_seconds"] = serde_json::json!(follow_probe_timestamp());
        state["receive_timeout_seconds"] = serde_json::json!(receive_timeout.as_secs_f64());
        read_main_milestone(milestone.as_deref(), &mut state);
        publish_follow_probe(probe.directory.as_deref(), pid, &state);
        let event =
            receiver.recv_timeout(receive_deadline.saturating_duration_since(Instant::now()));
        events.push(format!("{phase} at {:?}: {event:?}", started.elapsed()));
        state["status"] = serde_json::json!("received");
        state["events"] = serde_json::json!(events);
        let ended = follow_probe_timestamp();
        state["receive_ended_unix_seconds"] = serde_json::json!(ended);
        state["receive_ended_by_phase"][phase] = serde_json::json!(ended);
        read_main_milestone(milestone.as_deref(), &mut state);
        publish_follow_probe(probe.directory.as_deref(), pid, &state);
        let (_, line) = event.with_context(|| format!("Failed to receive {phase}"))?;
        let line = line.with_context(|| format!("Failed to read {phase}"))?;
        anyhow::ensure!(line == expected, "Unexpected {phase}: {line:?}");
        Ok::<_, anyhow::Error>(())
    };
    // Return errors to the cleanup below; never append unless backlog readiness succeeded.
    let result = (|| {
        receive(&out_rx, "initial backlog stdout", HTTP_LINE)?;
        let mut file = std::fs::OpenOptions::new().append(true).open(path)?;
        if split_append {
            write!(file, "{DRIVE_MUTATION_LINE}")?;
            let pending = out_rx.recv_timeout(PARTIAL_WAIT);
            anyhow::ensure!(
                matches!(pending, Err(std::sync::mpsc::RecvTimeoutError::Timeout)),
                "Unexpected output before appended newline: {pending:?}"
            );
            writeln!(file, "\njunk")?;
        } else {
            writeln!(file, "{DRIVE_MUTATION_LINE}\njunk")?;
        }
        receive(&out_rx, "recovered appended stdout", DRIVE_MUTATION_LINE)?;
        receive(
            &err_rx,
            "malformed-line stderr",
            &format!(
                "warning: skipped 1 unparseable line in {} (lines 3)",
                path.display()
            ),
        )?;
        // Leave the follower alive across later polls to catch replayed records.
        let quiet = out_rx.recv_timeout(PARTIAL_WAIT);
        anyhow::ensure!(
            matches!(quiet, Err(std::sync::mpsc::RecvTimeoutError::Timeout)),
            "Unexpected stdout after recovery: {quiet:?}"
        );
        Ok::<_, anyhow::Error>(())
    })();
    state["status"] = serde_json::json!("cleanup");
    state["cleanup_started_unix_seconds"] = serde_json::json!(follow_probe_timestamp());
    read_main_milestone(milestone.as_deref(), &mut state);
    let before_kill = child.try_wait();
    // Reap and join BOTH readers before reporting even a timeout or write failure.
    let killed = child.kill();
    let reaped = child.wait();
    let released = if hold_stdout {
        Some(release_stdout.send(()))
    } else {
        None
    };
    let out_join = out_reader.join();
    let err_join = err_reader.join();
    let late_stdout: Vec<_> = out_rx.try_iter().collect();
    let late_stderr: Vec<_> = err_rx.try_iter().collect();
    let diagnostics = format!(
        "pid={pid}, split_append={split_append}, elapsed={:?}, \
         child before kill={before_kill:?}, kill={killed:?}, wait={reaped:?}, release={released:?}, \
         stdout reader={out_join:?}, stderr reader={err_join:?}, \
         late stdout={late_stdout:?}, late stderr={late_stderr:?}\nevents:\n{}",
        started.elapsed(),
        events.join("\n")
    );
    state["status"] = serde_json::json!("reaped");
    state["cleanup_ended_unix_seconds"] = serde_json::json!(follow_probe_timestamp());
    state["diagnostics"] = serde_json::json!(diagnostics);
    publish_follow_probe(probe.directory.as_deref(), pid, &state);
    result.with_context(|| diagnostics.clone())?;
    anyhow::ensure!(
        matches!(before_kill, Ok(None)),
        "Follower exited: {diagnostics}"
    );
    anyhow::ensure!(
        killed.is_ok() && reaped.is_ok(),
        "Cleanup failed: {diagnostics}"
    );
    anyhow::ensure!(
        out_join.is_ok() && err_join.is_ok(),
        "Reader panicked: {diagnostics}"
    );
    anyhow::ensure!(
        late_stdout.is_empty() && late_stderr.is_empty(),
        "Extra output: {diagnostics}"
    );
    eprintln!("log follow recovery: {diagnostics}");
    Ok(())
}

#[test]
fn log_follow_recovers_appended_records_and_warns_on_stderr() {
    let probe = FollowProbe::from_env().unwrap();
    for split_append in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("log.jsonl");
        std::fs::write(&path, format!("{HTTP_LINE}\n{{partial")).unwrap();
        check_log_follow_recovery(
            &path,
            split_append,
            std::time::Duration::from_secs(10),
            false,
            &probe,
        )
        .unwrap();
    }
}

#[test]
fn log_follow_initial_timeout_reports_phase_and_reaps_before_returning() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("log.jsonl");
    let backlog = format!("{HTTP_LINE}\n{{partial");
    std::fs::write(&path, &backlog).unwrap();
    let error = check_log_follow_recovery(
        &path,
        false,
        std::time::Duration::ZERO,
        true,
        &FollowProbe::default(),
    )
    .unwrap_err();
    let diagnostic = format!("{error:#}");
    assert!(
        diagnostic.contains("Failed to receive initial backlog stdout"),
        "{diagnostic}"
    );
    assert!(diagnostic.contains("Timeout"), "{diagnostic}");
    assert!(diagnostic.contains("kill=Ok(())"), "{diagnostic}");
    assert!(diagnostic.contains("wait=Ok("), "{diagnostic}");
    assert!(diagnostic.contains("release=Some(Ok(()))"), "{diagnostic}");
    assert!(diagnostic.contains("stdout reader=Ok("), "{diagnostic}");
    assert!(diagnostic.contains("stderr reader=Ok("), "{diagnostic}");
    // Dependent appends must not run after startup/backlog readiness failed.
    assert_eq!(std::fs::read_to_string(path).unwrap(), backlog);
}

#[test]
fn log_follow_probe_sink_failure_does_not_bypass_timeout_cleanup() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("log.jsonl");
    let backlog = format!("{HTTP_LINE}\n{{partial");
    std::fs::write(&path, &backlog).unwrap();
    let probe = FollowProbe {
        directory: Some(home.path().join("missing-directory")),
        ..FollowProbe::default()
    };
    let error = check_log_follow_recovery(&path, false, std::time::Duration::ZERO, true, &probe)
        .unwrap_err();
    let diagnostic = format!("{error:#}");
    assert!(diagnostic.contains("Failed to receive initial backlog stdout"));
    assert!(diagnostic.contains("kill=Ok(())"));
    assert!(diagnostic.contains("wait=Ok("));
    assert!(diagnostic.contains("stdout reader=Ok("));
    assert!(diagnostic.contains("stderr reader=Ok("));
    assert_eq!(std::fs::read_to_string(path).unwrap(), backlog);
}

#[test]
fn log_follow_probe_retains_phase_and_cleanup_evidence() {
    let home = tempfile::tempdir().unwrap();
    let sink = tempfile::tempdir().unwrap();
    let path = home.path().join("log.jsonl");
    std::fs::write(&path, format!("{HTTP_LINE}\n{{partial")).unwrap();
    let probe = FollowProbe {
        directory: Some(sink.path().to_path_buf()),
        reader_delay: std::time::Duration::from_millis(50),
    };
    check_log_follow_recovery(
        &path,
        false,
        std::time::Duration::from_secs(10),
        false,
        &probe,
    )
    .unwrap();
    let mut names: Vec<_> = std::fs::read_dir(sink.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    // One follower snapshot, plus the milestone the follower wrote on entering `main`.
    assert_eq!(names.len(), 2, "{names:?}");
    assert_eq!(names[1], "main-immediate.json");
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(sink.path().join(&names[0])).unwrap()).unwrap();
    assert!(names[0].starts_with("follower-"), "{names:?}");
    // The milestone separates the spawn request, entry to `main` and the first output.
    let main = &state["main_milestone"];
    assert_eq!(main["pid"], state["pid"]);
    let requested = state["spawn_requested_unix_seconds"].as_f64().unwrap();
    let entered = main["main_unix_seconds"].as_f64().unwrap();
    let received = state["receive_ended_by_phase"]["initial backlog stdout"]
        .as_f64()
        .unwrap();
    assert!(requested <= state["spawned_unix_seconds"].as_f64().unwrap());
    // Two processes' wall clocks: allow a second for a clock step rather than flake on one.
    assert!(
        requested - 1.0 <= entered && entered <= received + 1.0,
        "{state}"
    );
    assert_eq!(state["status"], "reaped");
    assert_eq!(state["harness_pid"], std::process::id());
    assert_eq!(state["events"].as_array().unwrap().len(), 3);
    assert!(state["diagnostics"]
        .as_str()
        .unwrap()
        .contains("kill=Ok(())"));
    assert!(
        state["cleanup_ended_unix_seconds"].as_f64().unwrap()
            >= state["cleanup_started_unix_seconds"].as_f64().unwrap()
    );
}

#[test]
fn log_warns_about_unparseable_lines_but_leaves_stdout_and_exit_code_alone() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("log.jsonl");
    // Two corrupt lines among good ones, plus a blank line and a trailing partial line.
    std::fs::write(
        &path,
        format!("not json\n{HTTP_LINE}\n\n{{\"id\":\n{DRIVE_MUTATION_LINE}\n{{\"id\":\"3\",\"ki"),
    )
    .unwrap();

    let output = gwi(home.path(), &["log", "-o", "json"]);

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("{HTTP_LINE}\n{DRIVE_MUTATION_LINE}\n")
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        format!(
            "warning: skipped 3 unparseable lines in {} (lines 1, 4, 6)\n",
            path.display()
        )
    );

    // Retain only five positions even when a filter and limit hide every record.
    std::fs::write(&path, "\n\r\njunk\njunk\njunk\njunk\njunk\njunk\njunk\n").unwrap();
    let output = gwi(
        home.path(),
        &["log", "-o", "json", "--limit", "0", "--service", "drive"],
    );
    assert!(output.status.success());
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        format!(
            "warning: skipped 7 unparseable lines in {} (lines 3, 4, 5, 6, 7 and 2 more)\n",
            path.display()
        )
    );

    // A clean log, blank lines and a complete unterminated record stay quiet.
    std::fs::write(&path, format!("{HTTP_LINE}\n\n{DRIVE_MUTATION_LINE}")).unwrap();
    let output = gwi(home.path(), &["log", "-o", "json"]);
    assert!(output.status.success());
    assert_eq!(output.stderr, b"");
}

#[test]
fn log_warns_on_a_status_word_no_drive_mutation_has_but_still_exits_zero() {
    let home = tempfile::tempdir().unwrap();
    write_logs(home.path());

    for args in [
        ["log", "--status", "blokced"],
        ["log", "--query", "status:blokced"],
    ] {
        let typo = gwi(home.path(), &args);
        assert!(typo.status.success(), "{args:?}");
        assert_eq!(typo.stdout, b"", "{args:?}");
        let stderr = String::from_utf8_lossy(&typo.stderr);
        assert!(stderr.contains("`blokced`"), "{stderr}");
        assert!(stderr.contains("Did you mean `blocked`?"), "{stderr}");
    }

    // A status that is present, and a numeric status, stay quiet.
    for args in [
        ["log", "--status", "blocked"],
        ["log", "--query", "status:blocked"],
        ["log", "--status", "5xx"],
    ] {
        let output = gwi(home.path(), &args);
        assert!(output.status.success(), "{args:?}");
        assert_eq!(output.stderr, b"", "{args:?}");
    }

    // A valid word no record has still says so, without a suggestion.
    let absent = gwi(home.path(), &["log", "--status", "written"]);
    assert!(absent.status.success());
    let stderr = String::from_utf8_lossy(&absent.stderr);
    assert!(stderr.contains("`written`"), "{stderr}");
    assert!(!stderr.contains("Did you mean"), "{stderr}");

    // With no `drivemutation` record in the log there is nothing to judge by.
    std::fs::write(home.path().join("log.jsonl"), format!("{HTTP_LINE}\n")).unwrap();
    let output = gwi(home.path(), &["log", "--status", "blokced"]);
    assert!(output.status.success());
    assert_eq!(output.stderr, b"");
}

#[test]
fn log_prints_field_and_status_warnings_together_even_with_a_limit() {
    let home = tempfile::tempdir().unwrap();
    write_logs(home.path());

    let output = gwi(
        home.path(),
        &[
            "log",
            "--limit",
            "1",
            "--query",
            "servce:drive status:blokced",
        ],
    );
    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Did you mean `service`?"), "{stderr}");
    assert!(stderr.contains("Did you mean `blocked`?"), "{stderr}");
}

#[test]
fn log_query_quoted_not_is_a_literal_and_status_accepts_drive_statuses() {
    let home = tempfile::tempdir().unwrap();
    write_logs(home.path());

    // `report.pdf` is in the file name; the quoted `"not"` is not an operator.
    let output = gwi(home.path(), &["log", "--query", "report \"not\""]);
    assert!(output.status.success());
    assert_eq!(output.stdout, b"", "no record contains the word `not`");
    let output = gwi(home.path(), &["log", "--query", "report NOT gmail"]);
    assert_eq!(String::from_utf8_lossy(&output.stdout).lines().count(), 1);

    let flag = gwi(home.path(), &["log", "--status", "blocked"]);
    let query = gwi(home.path(), &["log", "--query", "status:blocked"]);
    assert!(flag.status.success());
    assert_eq!(flag.stdout, query.stdout);
    assert!(String::from_utf8_lossy(&flag.stdout).contains("drive move"));
}

#[test]
fn log_rejects_malformed_statuses_before_scanning_an_empty_log() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("log.jsonl"), "").unwrap();

    for (spec, bad_value) in [
        ("9xx", "9xx"),
        (">=abc", ">=abc"),
        ("20x", "20x"),
        ("blocked,4xx", "4xx"),
        ("4xx,blocked", "blocked"),
        ("blocked,>=400", ">=400"),
        (">=400,blocked", ">=400,blocked"),
    ] {
        let query = format!("status:{spec}");
        for (flag, value) in [("--status", spec), ("--query", query.as_str())] {
            let output = gwi(home.path(), &["log", flag, value]);
            assert!(!output.status.success(), "{flag} {value}");
            assert!(output.stdout.is_empty(), "{flag} {value}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains(bad_value), "{flag} {value}: {stderr}");
            if flag == "--query" {
                assert!(stderr.contains("invalid --query"), "{stderr}");
            }
        }
    }
}

#[test]
fn log_prune_trims_the_request_log_but_never_the_audit_log() {
    let home = tempfile::tempdir().unwrap();
    write_logs(home.path());

    let output = gwi(home.path(), &["log", "prune", "--older-than", "1d"]);

    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("Removed 2 record(s)"));
    assert_eq!(
        std::fs::read_to_string(home.path().join("log.jsonl")).unwrap(),
        ""
    );
    assert_eq!(
        std::fs::read_to_string(home.path().join("audit.jsonl")).unwrap(),
        format!("{AUDIT_LINE}\n")
    );

    // `--audit` is refused rather than ignored.
    let refused = gwi(
        home.path(),
        &["log", "prune", "--audit", "--older-than", "1d"],
    );
    assert_eq!(refused.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("does not support --audit"));
    assert_eq!(
        std::fs::read_to_string(home.path().join("audit.jsonl")).unwrap(),
        format!("{AUDIT_LINE}\n")
    );
}

#[test]
fn log_follow_exits_when_its_output_pipe_closes() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let home = tempfile::tempdir().unwrap();
    // Far more than a pipe buffer holds, so the child is still writing the backlog
    // when the reader goes away and its next write fails with `EPIPE`.
    std::fs::write(
        home.path().join("log.jsonl"),
        format!("{HTTP_LINE}\n").repeat(5000),
    )
    .unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_gwi"));
    let mut child = common::isolate(&mut child, home.path())
        .args(["log", "--follow", "-o", "json"])
        .env("HOME", home.path())
        .env("GWI_LOG_FILE", home.path().join("log.jsonl"))
        .env("GWI_AUDIT_LOG_FILE", home.path().join("audit.jsonl"))
        .env("GWI_LOG_DISABLE", "1")
        .stdout(Stdio::piped())
        .spawn()
        .expect("failed to run the gwi binary");

    // Like `| head -1`: read one line, then close the pipe.
    let mut first = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut first)
        .unwrap();
    assert_eq!(first.trim_end(), HTTP_LINE);

    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("gwi log --follow kept running after its output pipe closed");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success(), "{status}");
}

/// An idle follow writes nothing, so it can't learn from a failed write that its
/// reader has gone; it has to notice the hangup itself.
#[cfg(unix)]
#[test]
fn log_follow_exits_when_its_output_pipe_closes_while_idle() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let home = tempfile::tempdir().unwrap();
    // Small enough for the pipe buffer, so no write fails, and nothing is appended.
    std::fs::write(home.path().join("log.jsonl"), format!("{HTTP_LINE}\n")).unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_gwi"));
    let mut child = common::isolate(&mut command, home.path())
        .args(["log", "--follow", "-o", "json"])
        .env("HOME", home.path())
        .env("GWI_LOG_FILE", home.path().join("log.jsonl"))
        .env("GWI_AUDIT_LOG_FILE", home.path().join("audit.jsonl"))
        .env("GWI_LOG_DISABLE", "1")
        .stdout(Stdio::piped())
        .spawn()
        .expect("failed to run the gwi binary");

    // Like `| head -1`: read the one line, then close the pipe.
    let mut first = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut first)
        .unwrap();
    assert_eq!(first.trim_end(), HTTP_LINE);

    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("an idle gwi log --follow kept running after its output pipe closed");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success(), "{status}");
}
