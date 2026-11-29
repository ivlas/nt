use std::fs;
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use rusqlite::{Connection, params};

fn run(home: &Path, arguments: &[&str], stdin: Option<&str>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_nt"));
    command.env("HOME", home).args(arguments);
    if stdin.is_some() {
        command.stdin(Stdio::piped());
    } else {
        command.stdin(Stdio::null());
    }
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    if let Some(stdin) = stdin {
        let mut child_stdin = child.stdin.take().unwrap();
        match child_stdin.write_all(stdin.as_bytes()) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::BrokenPipe => {}
            Err(error) => panic!("failed to write child stdin: {error}"),
        }
    }
    child.wait_with_output().unwrap()
}

fn success(home: &Path, arguments: &[&str], stdin: Option<&str>) -> String {
    let output = run(home, arguments, stdin);
    assert!(
        output.status.success(),
        "nt {arguments:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    String::from_utf8(output.stdout).unwrap()
}

fn add(home: &Path, body: &str, metadata: &[&str]) -> String {
    let mut arguments = vec!["add"];
    arguments.extend_from_slice(metadata);
    success(home, &arguments, Some(body))
        .trim()
        .strip_prefix("saved ")
        .unwrap()
        .to_string()
}

#[test]
fn revisions_persist_across_cli_processes() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    let first = add(home.path(), "# First", &[]);
    let second = add(home.path(), "# Second", &[]);
    success(home.path(), &["edit", &first, "--", "# First"], None);

    let connection = Connection::open(home.path().join(".nt/nt.sqlite3")).unwrap();
    let current: i64 = connection
        .query_row("SELECT revision FROM global_revision", [], |row| row.get(0))
        .unwrap();
    let revisions = connection
        .prepare(
            "SELECT id, note_revision FROM notes
             WHERE id IN (?1, ?2) ORDER BY note_revision",
        )
        .unwrap()
        .query_map(params![first, second], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();

    assert_eq!(current, 2);
    assert_eq!(revisions.len(), 2);
    assert_eq!(revisions[0].1, 1);
    assert_eq!(revisions[1].1, 2);
}

#[test]
fn mutation_revision_preconditions_succeed_or_report_retryable_conflicts() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    let id = add(home.path(), "# Original", &[]);

    assert_eq!(
        success(
            home.path(),
            &["edit", &id, "if-rev:1", "--", "# Edited"],
            None,
        ),
        format!("updated {id}\n")
    );
    let stale = run(home.path(), &["tag", &id, "+rust", "if-rev:1"], None);
    assert_eq!(stale.status.code(), Some(4));
    assert!(stale.stdout.is_empty());
    assert_eq!(
        String::from_utf8(stale.stderr).unwrap(),
        format!("error: note revision conflict: {id} (expected 1, found 2); retry\n")
    );
    assert_eq!(success(home.path(), &["show", &id], None), "# Edited");
    assert_eq!(success(home.path(), &["list", "tag:rust"], None), "");

    let invalid = run(home.path(), &["move", &id, "work", "if-rev:0"], None);
    assert_eq!(invalid.status.code(), Some(2));
    assert!(invalid.stdout.is_empty());
}

#[test]
fn changes_stream_stable_jsonl_strictly_after_the_cursor() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    let first = add(home.path(), "# First", &[]);
    let second = add(home.path(), "# Second", &[]);
    success(home.path(), &["tag", &first, "+rust"], None);
    success(home.path(), &["rm", &second], None);

    let output = success(home.path(), &["changes", "since:1"], None);
    assert_eq!(
        output,
        format!(
            "{{\"revision\":2,\"operation\":\"add\",\"id\":\"{second}\"}}\n\
             {{\"revision\":3,\"operation\":\"metadata\",\"id\":\"{first}\"}}\n\
             {{\"revision\":4,\"operation\":\"remove\",\"id\":\"{second}\"}}\n"
        )
    );
    assert_eq!(success(home.path(), &["changes", "since:4"], None), "");

    let invalid = run(home.path(), &["changes", "since:-1"], None);
    assert_eq!(invalid.status.code(), Some(2));
    assert_eq!(invalid.stdout, b"");
    assert_eq!(invalid.stderr, b"error: invalid changes cursor: since:-1\n");
}

fn seed_matching_notes(home: &Path, count: usize) {
    let mut connection = Connection::open(home.join(".nt/nt.sqlite3")).unwrap();
    let transaction = connection.transaction().unwrap();
    {
        let mut statement = transaction
            .prepare(
                "INSERT INTO notes(id, collection, body, title, created, updated, note_revision)
                 VALUES (?1, 'inbox', ?2, ?3, '2026-01-01T00:00:00Z',
                          '2026-01-01T00:00:00Z', 1)",
            )
            .unwrap();
        for index in 0..count {
            statement
                .execute(params![
                    format!("018fbe0a-6c00-7000-8000-{index:012x}"),
                    format!("# Note {index}\nrust streaming"),
                    format!("Note {index}"),
                ])
                .unwrap();
        }
    }
    transaction.commit().unwrap();
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;

    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

struct RestorePermissions {
    path: PathBuf,
    permissions: fs::Permissions,
}

impl Drop for RestorePermissions {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.path, self.permissions.clone());
    }
}

#[cfg(unix)]
#[test]
fn init_creates_private_canonical_storage_without_changing_home() {
    use std::os::unix::fs::PermissionsExt;

    let home = tempfile::tempdir().unwrap();
    fs::set_permissions(home.path(), fs::Permissions::from_mode(0o751)).unwrap();

    assert_eq!(success(home.path(), &["init"], None), "initialized\n");
    assert_eq!(mode(home.path()), 0o751);
    assert_eq!(mode(&home.path().join(".nt")), 0o700);
    assert_eq!(mode(&home.path().join(".nt/nt.sqlite3")), 0o600);
}

#[test]
fn invalid_home_values_cannot_create_working_directory_files() {
    for (home, user_profile) in [
        (Some(""), None),
        (Some("relative/home"), None),
        (Some(""), Some("relative/home")),
        (None, Some("")),
        (None, None),
    ] {
        for arguments in [&["init"][..], &["init", "skills"][..]] {
            let working_directory = tempfile::tempdir().unwrap();
            let mut command = Command::new(env!("CARGO_BIN_EXE_nt"));
            command
                .current_dir(working_directory.path())
                .args(arguments);
            match home {
                Some(value) => {
                    command.env("HOME", value);
                }
                None => {
                    command.env_remove("HOME");
                }
            }
            match user_profile {
                Some(value) => {
                    command.env("USERPROFILE", value);
                }
                None => {
                    command.env_remove("USERPROFILE");
                }
            }
            let output = command.output().unwrap();

            assert!(!output.status.success());
            assert_eq!(output.stdout, b"");
            assert_eq!(output.stderr, b"error: home directory not found\n");
            assert_eq!(working_directory.path().read_dir().unwrap().count(), 0);
        }
    }
}

#[test]
fn unusual_home_paths_support_complete_storage_workflows() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home with spaces and unicode-界");
    fs::create_dir(&home).unwrap();

    assert_eq!(success(&home, &["init"], None), "initialized\n");
    let id = add(&home, "# Unusual path\nBody", &[]);
    assert_eq!(success(&home, &["show", &id], None), "# Unusual path\nBody");
}

#[cfg(target_os = "linux")]
#[test]
fn non_utf8_home_paths_round_trip_through_the_cli() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let root = tempfile::tempdir().unwrap();
    let home = root
        .path()
        .join(OsString::from_vec(b"non-utf8-\xff-home".to_vec()));
    fs::create_dir(&home).unwrap();

    assert_eq!(success(&home, &["init"], None), "initialized\n");
    let id = add(&home, "# Non UTF-8 home", &[]);
    assert_eq!(success(&home, &["show", &id], None), "# Non UTF-8 home");
}

#[test]
fn read_only_commands_work_on_non_writable_databases() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    let id = add(home.path(), "# Read only", &["tag:rust"]);
    let database = home.path().join(".nt/nt.sqlite3");
    let original_permissions = fs::metadata(&database).unwrap().permissions();
    let _restore = RestorePermissions {
        path: database.clone(),
        permissions: original_permissions.clone(),
    };
    let mut permissions = original_permissions;
    permissions.set_readonly(true);
    fs::set_permissions(&database, permissions).unwrap();

    assert_eq!(success(home.path(), &["show", &id], None), "# Read only");
    let listed = success(home.path(), &["list", "tag:rust"], None);
    assert_summary_row(&listed, &id, "inbox", "Read only", &["rust"], 0);
    let read: serde_json::Value =
        serde_json::from_str(success(home.path(), &["read", "tag:rust"], None).trim()).unwrap();
    assert_eq!(read["body"], "# Read only");
    let found = success(home.path(), &["find", "read"], None);
    assert_summary_row(&found, &id, "inbox", "Read only", &["rust"], 0);
    assert_eq!(success(home.path(), &["list", "tags"], None), "\"rust\"\n");
    assert_eq!(
        success(home.path(), &["list", "collections"], None),
        "\"inbox\"\n"
    );
}

#[test]
fn read_batches_exact_ids_with_canonical_order_and_complete_bodies() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    let first = add(home.path(), "# First\n\nComplete first body.", &[]);
    let second = add(home.path(), "# Second\n\nComplete second body.", &[]);
    let omitted = add(home.path(), "# Omitted", &[]);
    Connection::open(home.path().join(".nt/nt.sqlite3"))
        .unwrap()
        .execute(
            "UPDATE notes SET updated = '2026-01-01T00:00:00Z' WHERE id IN (?1, ?2, ?3)",
            params![first, second, omitted],
        )
        .unwrap();
    let missing = "018fbe0a-6c00-7000-8000-ffffffffffff";

    let output = success(
        home.path(),
        &[
            "read",
            &format!("id:{first}"),
            &format!("id:{missing}"),
            &format!("id:{second}"),
            &format!("id:{first}"),
        ],
        None,
    );
    let notes = output
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>();
    let mut expected_ids = [first.as_str(), second.as_str()];
    expected_ids.sort_by(|left, right| right.cmp(left));

    assert_eq!(notes.len(), 2);
    assert_eq!(notes[0]["id"], expected_ids[0]);
    assert_eq!(notes[1]["id"], expected_ids[1]);
    assert!(
        notes
            .iter()
            .any(|note| note["body"] == "# First\n\nComplete first body.")
    );
    assert!(
        notes
            .iter()
            .any(|note| note["body"] == "# Second\n\nComplete second body.")
    );
    assert!(!output.contains(&omitted));
}

#[test]
fn read_accepts_thousands_of_exact_ids_through_stdin() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    seed_matching_notes(home.path(), 2_000);
    let mut requested = (0..2_000)
        .rev()
        .map(|index| format!("018fbe0a-6c00-7000-8000-{index:012x}"))
        .collect::<Vec<_>>();
    requested.push(requested[0].clone());
    requested.push("018fbe0a-6c00-7000-8000-ffffffffffff".to_string());
    let input = requested.join("\n");

    let output = success(home.path(), &["read", "id:-"], Some(&input));
    let notes = output
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>();

    assert_eq!(notes.len(), 2_000);
    assert_eq!(notes[0]["id"], "018fbe0a-6c00-7000-8000-0000000007cf");
    assert_eq!(notes[0]["body"], "# Note 1999\nrust streaming");
    assert_eq!(notes[1_999]["id"], "018fbe0a-6c00-7000-8000-000000000000");
}

#[test]
fn read_handles_empty_and_rejects_invalid_and_duplicate_stdin_id_inputs() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);

    let empty = success(home.path(), &["read", "id:-"], Some(""));
    assert!(empty.is_empty());

    let blank = run(home.path(), &["read", "id:-"], Some("\n"));
    assert_eq!(blank.status.code(), Some(2));

    let invalid = run(home.path(), &["read", "id:-"], Some("not-an-id\n"));
    assert_eq!(invalid.status.code(), Some(2));
    assert_eq!(invalid.stderr, b"error: invalid note id: not-an-id\n");

    let duplicate = run(home.path(), &["read", "id:-", "id:-"], Some(""));
    assert_eq!(duplicate.status.code(), Some(2));
    assert_eq!(duplicate.stderr, b"error: invalid filter: duplicate id:-\n");
}

#[test]
fn batch_mutations_accept_crlf_and_reject_invalid_stdin_before_storage() {
    let home = tempfile::tempdir().unwrap();
    let missing = "018fbe0a-6c00-7000-8000-000000000099";

    for input in ["", "\n", "not-an-id\n", &format!("{missing}\n{missing}\n")] {
        let output = run(home.path(), &["tag", "id:-", "+rust"], Some(input));
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(!home.path().join(".nt").exists());
    }

    success(home.path(), &["init"], None);
    let first = add(home.path(), "# First", &[]);
    let second = add(home.path(), "# Second", &[]);
    assert_eq!(
        success(
            home.path(),
            &["move", "id:-", "archive"],
            Some(&format!("{first}\n")),
        ),
        "moved 1 archive\n"
    );
    let input = format!("{first}\r\n{second}\r\n");
    assert_eq!(
        success(home.path(), &["tag", "id:-", "+rust"], Some(&input)),
        "tagged 2 +rust\n"
    );
    let guarded = run(
        home.path(),
        &["move", "id:-", "archive", "if-rev:1"],
        Some(&input),
    );
    assert_eq!(guarded.status.code(), Some(2));
    assert_eq!(
        guarded.stderr,
        b"error: invalid revision precondition: if-rev:1 with id:-\n"
    );
}

#[test]
fn batch_tag_and_move_use_one_revision_for_only_changed_notes() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    let first = add(home.path(), "# First", &["tag:rust"]);
    let second = add(home.path(), "# Second", &[]);
    let third = add(home.path(), "# Third", &[]);
    success(home.path(), &["move", &third, "archive"], None);
    let input = format!("{first}\n{second}\n{third}\n");

    assert_eq!(
        success(home.path(), &["tag", "id:-", "+rust"], Some(&input)),
        "tagged 3 +rust\n"
    );
    let connection = Connection::open(home.path().join(".nt/nt.sqlite3")).unwrap();
    let tag_revision: i64 = connection
        .query_row("SELECT revision FROM global_revision", [], |row| row.get(0))
        .unwrap();
    let tagged = connection
        .prepare(
            "SELECT id, note_revision FROM notes
             WHERE id IN (?1, ?2, ?3) ORDER BY id",
        )
        .unwrap()
        .query_map(params![first, second, third], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        tagged
            .iter()
            .filter(|(_, revision)| *revision == tag_revision)
            .count(),
        2
    );
    let tag_changes: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM note_changes
             WHERE revision = ?1 AND operation = 'metadata'",
            [tag_revision],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(tag_changes, 2);
    drop(connection);

    success(home.path(), &["tag", "id:-", "+rust"], Some(&input));
    let connection = Connection::open(home.path().join(".nt/nt.sqlite3")).unwrap();
    assert_eq!(
        connection
            .query_row("SELECT revision FROM global_revision", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        tag_revision
    );
    drop(connection);

    assert_eq!(
        success(home.path(), &["move", "id:-", "archive"], Some(&input)),
        "moved 3 archive\n"
    );
    let connection = Connection::open(home.path().join(".nt/nt.sqlite3")).unwrap();
    let move_revision: i64 = connection
        .query_row("SELECT revision FROM global_revision", [], |row| row.get(0))
        .unwrap();
    assert_eq!(move_revision, tag_revision + 1);
    let moved_at_revision: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM notes WHERE note_revision = ?1",
            [move_revision],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(moved_at_revision, 2);
}

#[test]
fn batch_mutations_handle_thousands_and_roll_back_missing_ids() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    seed_matching_notes(home.path(), 1_001);
    let input = (0..1_001)
        .map(|index| format!("018fbe0a-6c00-7000-8000-{index:012x}"))
        .collect::<Vec<_>>()
        .join("\n");

    assert_eq!(
        success(home.path(), &["tag", "id:-", "+bulk"], Some(&input)),
        "tagged 1001 +bulk\n"
    );
    let connection = Connection::open(home.path().join(".nt/nt.sqlite3")).unwrap();
    let tagged: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM note_tags WHERE tag = 'bulk'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let revisions: i64 = connection
        .query_row(
            "SELECT COUNT(DISTINCT note_revision) FROM notes",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!((tagged, revisions), (1_001, 1));
    drop(connection);

    let missing = "018fbe0a-6c00-7000-8000-ffffffffffff";
    let failed_input = format!("018fbe0a-6c00-7000-8000-000000000000\n{missing}\n");
    let failed = run(
        home.path(),
        &["move", "id:-", "should-not-apply"],
        Some(&failed_input),
    );
    assert_eq!(failed.status.code(), Some(3));
    let connection = Connection::open(home.path().join(".nt/nt.sqlite3")).unwrap();
    let moved: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM notes WHERE collection = 'should-not-apply'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(moved, 0);
}

#[test]
fn batch_remove_cleans_backlinks_with_one_deduplicated_revision() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    let first = add(home.path(), "# First target", &[]);
    let second = add(home.path(), "# Second target", &[]);
    let source = add(
        home.path(),
        "# Source",
        &[&format!("link:{first},{second}")],
    );
    let input = format!("{first}\n{second}\n");

    assert_eq!(
        success(home.path(), &["rm", "id:-"], Some(&input)),
        "removed 2\n"
    );
    let connection = Connection::open(home.path().join(".nt/nt.sqlite3")).unwrap();
    let revision: i64 = connection
        .query_row("SELECT revision FROM global_revision", [], |row| row.get(0))
        .unwrap();
    let changes = connection
        .prepare(
            "SELECT note_id, operation FROM note_changes
             WHERE revision = ?1 ORDER BY note_id",
        )
        .unwrap()
        .query_map([revision], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(changes.len(), 3);
    assert_eq!(
        changes
            .iter()
            .filter(|(id, operation)| id == &source && operation == "metadata")
            .count(),
        1
    );
    assert_eq!(
        changes
            .iter()
            .filter(|(_, operation)| operation == "remove")
            .count(),
        2
    );
    let links: i64 = connection
        .query_row("SELECT COUNT(*) FROM note_links", [], |row| row.get(0))
        .unwrap();
    assert_eq!(links, 0);
}

#[test]
fn complete_cli_workflow_matches_the_stable_contract() {
    let home = tempfile::tempdir().unwrap();
    assert_eq!(success(home.path(), &["init"], None), "initialized\n");
    assert_eq!(
        success(home.path(), &["init"], None),
        "already initialized\n"
    );

    let target = add(home.path(), "# Target", &[]);
    let source = add(
        home.path(),
        "# Storage\n\nCafé ownership.",
        &["collection:work/nt", "tag:rust,sqlite"],
    );
    assert_eq!(
        success(home.path(), &["show", &source], None),
        "# Storage\n\nCafé ownership."
    );
    assert_eq!(
        success(home.path(), &["tag", &source, "+rust"], None),
        format!("tagged {source} +rust\n")
    );
    assert_eq!(
        success(home.path(), &["move", &source, "research/sqlite"], None),
        format!("moved {source} research/sqlite\n")
    );
    assert_eq!(
        success(home.path(), &["link", &source, &format!("+{target}")], None),
        format!("linked {source} +{target}\n")
    );
    assert_eq!(
        success(
            home.path(),
            &["edit", &source],
            Some("# Updated\n\nBorrowing café storage."),
        ),
        format!("updated {source}\n")
    );

    let row = success(
        home.path(),
        &[
            "list",
            "collection:research/sqlite",
            "tag:rust",
            &format!("links-to:{target}"),
        ],
        None,
    );
    assert_summary_row(
        &row,
        &source,
        "research/sqlite",
        "Updated",
        &["rust", "sqlite"],
        1,
    );
    let found = success(home.path(), &["find", "borrowing cafe", "tag:rust"], None);
    assert_summary_row(
        &found,
        &source,
        "research/sqlite",
        "Updated",
        &["rust", "sqlite"],
        1,
    );
    let linked_target = success(
        home.path(),
        &["list", &format!("linked-from:{source}")],
        None,
    );
    assert_summary_row(&linked_target, &target, "inbox", "Target", &[], 0);
    let found_target = success(
        home.path(),
        &["find", "target", &format!("linked-from:{source}")],
        None,
    );
    assert_summary_row(&found_target, &target, "inbox", "Target", &[], 0);
    assert_eq!(
        success(home.path(), &["list", "tags"], None),
        "\"rust\"\n\"sqlite\"\n"
    );
    assert_eq!(
        success(home.path(), &["list", "collections"], None),
        "\"inbox\"\n\"research/sqlite\"\n"
    );

    assert_eq!(success(home.path(), &["rm", &target], None), "removed 1\n");
    let connection = Connection::open(home.path().join(".nt/nt.sqlite3")).unwrap();
    let links: i64 = connection
        .query_row("SELECT COUNT(*) FROM note_links", [], |row| row.get(0))
        .unwrap();
    let foreign_key_errors: i64 = connection
        .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!((links, foreign_key_errors), (0, 0));
}

#[test]
fn missing_storage_and_atomic_remove_leave_state_unchanged() {
    let home = tempfile::tempdir().unwrap();
    let missing = "018fbe0a-6c00-7000-8000-000000000001";
    let output = run(home.path(), &["show", missing], None);
    assert!(!output.status.success());
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(output.stdout, b"");
    assert_eq!(output.stderr, b"error: run nt init first\n");
    assert!(!home.path().join(".nt").exists());

    success(home.path(), &["init"], None);
    let existing = add(home.path(), "# Keep", &[]);
    let output = run(home.path(), &["rm", &existing, missing], None);
    assert!(!output.status.success());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        format!("error: note not found: {missing}\n")
    );
    assert_eq!(success(home.path(), &["show", &existing], None), "# Keep");
}

#[test]
fn process_exit_codes_distinguish_input_and_operational_errors() {
    let home = tempfile::tempdir().unwrap();
    let syntax = run(home.path(), &["show"], None);
    assert_eq!(syntax.status.code(), Some(2));

    success(home.path(), &["init"], None);
    let invalid_query = run(home.path(), &["list", "unknown:value"], None);
    assert_eq!(invalid_query.status.code(), Some(2));
    let invalid_read = run(home.path(), &["read", "unknown:value"], None);
    assert_eq!(invalid_read.status.code(), Some(2));

    let missing = run(
        home.path(),
        &["show", "018fbe0a-6c00-7000-8000-000000000001"],
        None,
    );
    assert_eq!(missing.status.code(), Some(3));
}

#[test]
fn invalid_persisted_values_are_operational_errors() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    add(home.path(), "# Invalid stored value", &[]);
    Connection::open(home.path().join(".nt/nt.sqlite3"))
        .unwrap()
        .execute_batch(
            "PRAGMA ignore_check_constraints = ON;
             UPDATE notes SET collection = 'Invalid';
             PRAGMA ignore_check_constraints = OFF;",
        )
        .unwrap();

    let output = run(home.path(), &["list", "collections"], None);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        output.stderr,
        b"error: stored note is invalid (row: 1, field: collection)\n"
    );
}

#[test]
fn multi_megabyte_bodies_round_trip_through_capture_edit_and_find() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    let body = format!("# Large\nneedle {}", "x".repeat(2 * 1024 * 1024));
    let id = add(home.path(), &body, &[]);

    assert_eq!(success(home.path(), &["show", &id], None), body);
    assert_summary_row(
        &success(home.path(), &["find", "needle"], None),
        &id,
        "inbox",
        "Large",
        &[],
        0,
    );

    let edited = format!(
        "# Edited large\nreplacement {}",
        "y".repeat(2 * 1024 * 1024)
    );
    success(home.path(), &["edit", &id], Some(&edited));
    assert_eq!(success(home.path(), &["show", &id], None), edited);
}

#[test]
fn read_streams_complete_filtered_notes_as_jsonl() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    let target = add(home.path(), "# Target", &[]);
    let body = "# Café storage\n\nFirst line.\nSecond line 界.";
    let source = add(
        home.path(),
        body,
        &[
            "collection:work/nt",
            "tag:rust,sqlite",
            &format!("link:{target}"),
        ],
    );
    add(home.path(), "# Unrelated", &["tag:other"]);

    let output = success(
        home.path(),
        &["read", "collection:work/nt", "tag:rust"],
        None,
    );
    assert_eq!(output.lines().count(), 1);
    assert!(output.starts_with("{\"id\":"));
    assert!(output.contains(",\"created\":"));
    assert!(output.contains(",\"updated\":"));
    assert!(output.contains(",\"collection\":"));
    assert!(output.contains(",\"title\":"));
    assert!(output.contains(",\"tags\":"));
    assert!(output.contains(",\"links\":"));
    assert!(output.contains(",\"body\":"));

    let note: serde_json::Value = serde_json::from_str(output.trim_end()).unwrap();
    assert_eq!(note["id"], source);
    assert_timestamp(&note["created"]);
    assert_timestamp(&note["updated"]);
    assert_eq!(note["collection"], "work/nt");
    assert_eq!(note["title"], "Café storage");
    assert_eq!(note["tags"], serde_json::json!(["rust", "sqlite"]));
    assert_eq!(note["links"], serde_json::json!([target]));
    assert_eq!(note["body"], body);

    assert_eq!(success(home.path(), &["read", "tag:missing"], None), "");
}

#[test]
fn read_order_and_explicit_limits_are_deterministic() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    seed_matching_notes(home.path(), 3);

    let all = success(home.path(), &["read"], None)
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(all.len(), 3);
    assert_eq!(all[0]["id"], "018fbe0a-6c00-7000-8000-000000000002");
    assert_eq!(all[1]["id"], "018fbe0a-6c00-7000-8000-000000000001");
    assert_eq!(all[2]["id"], "018fbe0a-6c00-7000-8000-000000000000");

    let limited = success(home.path(), &["read", "limit:2"], None)
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(limited, all[..2]);
}

#[test]
fn wal_readers_keep_their_snapshot_while_a_writer_commits() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    add(home.path(), "# First", &[]);
    let path = home.path().join(".nt/nt.sqlite3");
    let mut reader = Connection::open(path).unwrap();
    let transaction = reader.transaction().unwrap();
    let before: i64 = transaction
        .query_row("SELECT COUNT(*) FROM notes", [], |row| row.get(0))
        .unwrap();
    add(home.path(), "# Second", &[]);
    let snapshot: i64 = transaction
        .query_row("SELECT COUNT(*) FROM notes", [], |row| row.get(0))
        .unwrap();
    assert_eq!((before, snapshot), (1, 1));
    transaction.commit().unwrap();
    let after: i64 = reader
        .query_row("SELECT COUNT(*) FROM notes", [], |row| row.get(0))
        .unwrap();
    assert_eq!(after, 2);
}

#[test]
fn trailing_body_arguments_accept_empty_redirected_stdin() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    let output = success(
        home.path(),
        &["add", "tag:argument", "--", "# Argument body"],
        None,
    );
    let id = output.trim().strip_prefix("saved ").unwrap();
    assert_eq!(success(home.path(), &["show", id], None), "# Argument body");
}

#[test]
fn find_exits_cleanly_when_a_pipe_consumer_closes_early() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    seed_matching_notes(home.path(), 5000);
    Connection::open(home.path().join(".nt/nt.sqlite3"))
        .unwrap()
        .execute_batch(
            "PRAGMA ignore_check_constraints = ON;
             INSERT INTO notes(id, collection, body, title, created, updated, note_revision)
             VALUES ('malformed', 'inbox', '# Invalid\nrust streaming', 'Invalid',
                      '2000-01-01T00:00:00Z', '2000-01-01T00:00:00Z', 1);
             PRAGMA ignore_check_constraints = OFF;",
        )
        .unwrap();

    let mut nt = Command::new(env!("CARGO_BIN_EXE_nt"))
        .env("HOME", home.path())
        .args(["find", "rust"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(nt.stdout.take().unwrap());
    for _ in 0..100 {
        let mut line = String::new();
        assert_ne!(output.read_line(&mut line).unwrap(), 0);
    }
    drop(output);
    let output = nt.wait_with_output().unwrap();

    assert!(output.status.success());
    assert!(output.stderr.is_empty());
}

#[test]
fn read_exits_cleanly_when_a_pipe_consumer_closes_early() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    seed_matching_notes(home.path(), 5000);
    Connection::open(home.path().join(".nt/nt.sqlite3"))
        .unwrap()
        .execute_batch(
            "PRAGMA ignore_check_constraints = ON;
             INSERT INTO notes(id, collection, body, title, created, updated, note_revision)
             VALUES ('malformed', 'inbox', '# Invalid', 'Invalid',
                      '2000-01-01T00:00:00Z', '2000-01-01T00:00:00Z', 1);
             PRAGMA ignore_check_constraints = OFF;",
        )
        .unwrap();

    let mut nt = Command::new(env!("CARGO_BIN_EXE_nt"))
        .env("HOME", home.path())
        .arg("read")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(nt.stdout.take().unwrap());
    for _ in 0..100 {
        let mut line = String::new();
        assert_ne!(output.read_line(&mut line).unwrap(), 0);
        serde_json::from_str::<serde_json::Value>(&line).unwrap();
    }
    drop(output);
    let output = nt.wait_with_output().unwrap();

    assert!(output.status.success());
    assert!(output.stderr.is_empty());
}

#[test]
fn redirected_summaries_escape_titles_without_creating_extra_lines() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    let title = "A\t\"quoted\" \\ title";
    let id = add(home.path(), &format!("# {title}\nBody"), &[]);

    let output = success(home.path(), &["list"], None);

    assert_summary_row(output.trim_end(), &id, "inbox", title, &[], 0);
}

#[test]
fn init_skills_installs_once_without_touching_storage_or_overwriting() {
    let home = tempfile::tempdir().unwrap();
    let skill_path = home
        .path()
        .join(".agents")
        .join("skills")
        .join("nt")
        .join("SKILL.md");

    let first = success(home.path(), &["init", "skills"], None);
    assert_eq!(first, format!("installed {}\n", skill_path.display()));
    assert!(!home.path().join(".nt").exists());

    let content = fs::read_to_string(&skill_path).unwrap();
    assert_eq!(
        content.lines().take(2).collect::<Vec<_>>(),
        ["---", "name: nt"]
    );

    fs::write(&skill_path, "user customized skill\n").unwrap();
    let second = success(home.path(), &["init", "skills"], None);
    assert_eq!(
        second,
        format!("already installed {}\n", skill_path.display())
    );
    assert_eq!(
        fs::read_to_string(&skill_path).unwrap(),
        "user customized skill\n"
    );
}

#[test]
fn multi_op_tag_and_link_commit_atomically_in_one_revision() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    let source = add(home.path(), "# Source", &["tag:draft"]);
    let target_a = add(home.path(), "# Target A", &[]);
    let target_b = add(home.path(), "# Target B", &[]);
    let before = success(home.path(), &["changes", "head"], None);
    assert_eq!(before, "3\n");

    let tag_out = success(
        home.path(),
        &["tag", &source, "-draft", "+reviewed", "+rust", "if-rev:1"],
        None,
    );
    assert_eq!(tag_out, format!("tagged {source} -draft +reviewed +rust\n"));
    assert_eq!(success(home.path(), &["changes", "head"], None), "4\n");

    let link_out = success(
        home.path(),
        &[
            "link",
            &source,
            &format!("+{target_a}"),
            &format!("+{target_b}"),
            "if-rev:4",
        ],
        None,
    );
    assert_eq!(
        link_out,
        format!("linked {source} +{target_a} +{target_b}\n")
    );
    assert_eq!(success(home.path(), &["changes", "head"], None), "5\n");

    let swap_link = success(
        home.path(),
        &[
            "link",
            &source,
            &format!("-{target_a}"),
            &format!("+{target_b}"),
            "if-rev:5",
        ],
        None,
    );
    assert_eq!(
        swap_link,
        format!("linked {source} -{target_a} +{target_b}\n")
    );
    assert_eq!(success(home.path(), &["changes", "head"], None), "6\n");

    let record: serde_json::Value = serde_json::from_str(&success(
        home.path(),
        &["read", &format!("id:{source}")],
        None,
    ))
    .unwrap();
    assert_eq!(record["tags"], serde_json::json!(["reviewed", "rust"]));
    assert_eq!(record["links"], serde_json::json!([target_b]));

    let batch_tag = success(
        home.path(),
        &["tag", "id:-", "-rust", "+archived"],
        Some(&format!("{source}\n{target_a}\n")),
    );
    assert_eq!(batch_tag, "tagged 2 -rust +archived\n");
    assert_eq!(success(home.path(), &["changes", "head"], None), "7\n");
}

#[test]
fn collection_subtree_list_ids_find_separator_and_changes_head_compose() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    assert_eq!(success(home.path(), &["changes", "head"], None), "0\n");

    let root_work = add(home.path(), "# Root\nerror:timeout", &["collection:work"]);
    let child_work = add(
        home.path(),
        "# Child\nhttps://example.com",
        &["collection:work/nt"],
    );
    let deep_work = add(home.path(), "# Deep", &["collection:work/nt/rfcs"]);
    let sibling = add(home.path(), "# Sibling", &["collection:workshop"]);

    let ids = success(home.path(), &["list", "ids", "collection:work/*"], None);
    let parsed_ids: Vec<&str> = ids.lines().collect();
    assert_eq!(parsed_ids.len(), 3);
    assert!(parsed_ids.contains(&root_work.as_str()));
    assert!(parsed_ids.contains(&child_work.as_str()));
    assert!(parsed_ids.contains(&deep_work.as_str()));
    assert!(!parsed_ids.contains(&sibling.as_str()));

    let read_out = success(home.path(), &["read", "id:-"], Some(&ids));
    assert_eq!(read_out.lines().count(), 3);

    let negated_ids = success(home.path(), &["list", "ids", "not:collection:work/*"], None);
    assert_eq!(negated_ids, format!("{sibling}\n"));

    let found_colon = success(
        home.path(),
        &["find", "collection:work/*", "--", "error:timeout"],
        None,
    );
    assert_eq!(found_colon.lines().count(), 1);
    assert!(found_colon.contains(&root_work));

    let found_url = success(home.path(), &["find", "--", "https://example.com"], None);
    assert_eq!(found_url.lines().count(), 1);
    assert!(found_url.contains(&child_work));

    let head = success(home.path(), &["changes", "head"], None);
    assert_eq!(head, "4\n");
    assert!(
        success(
            home.path(),
            &["changes", &format!("since:{}", head.trim())],
            None
        )
        .is_empty()
    );
}

#[test]
fn multi_op_tag_and_link_enforce_atomicity_noops_conflicts_and_preconditions() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    let source = add(home.path(), "# Source", &["tag:draft"]);
    let target_a = add(home.path(), "# Target A", &["tag:keep"]);
    let missing = "018fbe0a-6c00-7000-8000-0000000000ff";
    assert_eq!(success(home.path(), &["changes", "head"], None), "2\n");

    // Conflicting ops on the same tag or link target are rejected with exit 2.
    let conflict_tag = run(home.path(), &["tag", &source, "+rust", "-rust"], None);
    assert_eq!(conflict_tag.status.code(), Some(2));
    let conflict_link = run(
        home.path(),
        &[
            "link",
            &source,
            &format!("+{missing}"),
            &format!("-{missing}"),
        ],
        None,
    );
    assert_eq!(conflict_link.status.code(), Some(2));
    assert_eq!(success(home.path(), &["changes", "head"], None), "2\n");

    // All-no-op multi-op tag and link do not advance revision.
    success(home.path(), &["tag", &source, "+draft", "-absent"], None);
    success(
        home.path(),
        &["link", &source, &format!("-{missing}")],
        None,
    );
    assert_eq!(success(home.path(), &["changes", "head"], None), "2\n");

    // Partial-failure multi-op link rolls back earlier valid ops.
    let partial_link = run(
        home.path(),
        &[
            "link",
            &source,
            &format!("+{target_a}"),
            &format!("+{missing}"),
        ],
        None,
    );
    assert_eq!(partial_link.status.code(), Some(3));
    assert_eq!(success(home.path(), &["changes", "head"], None), "2\n");

    // Single-operation self-links preserve source and revision error precedence.
    let missing_source = run(
        home.path(),
        &["link", missing, &format!("+{missing}")],
        None,
    );
    assert_eq!(missing_source.status.code(), Some(3));
    let stale_self_link = run(
        home.path(),
        &["link", &source, &format!("+{source}"), "if-rev:99"],
        None,
    );
    assert_eq!(stale_self_link.status.code(), Some(4));

    // Self-link in a non-first op fails with exit 2 and commits nothing.
    let self_link = run(
        home.path(),
        &[
            "link",
            &source,
            &format!("+{target_a}"),
            &format!("+{source}"),
        ],
        None,
    );
    assert_eq!(self_link.status.code(), Some(2));
    assert_eq!(success(home.path(), &["changes", "head"], None), "2\n");

    // Stale if-rev: on multi-op tag and link exits 4 and commits nothing.
    let stale_tag = run(
        home.path(),
        &["tag", &source, "-draft", "+rust", "if-rev:99"],
        None,
    );
    assert_eq!(stale_tag.status.code(), Some(4));
    let stale_link = run(
        home.path(),
        &["link", &source, &format!("+{target_a}"), "if-rev:99"],
        None,
    );
    assert_eq!(stale_link.status.code(), Some(4));
    assert_eq!(success(home.path(), &["changes", "head"], None), "2\n");

    // if-rev: is rejected on batch multi-op tag id:-.
    let batch_precond = run(
        home.path(),
        &["tag", "id:-", "+rust", "-draft", "if-rev:1"],
        Some(&format!("{source}\n")),
    );
    assert_eq!(batch_precond.status.code(), Some(2));
    assert_eq!(success(home.path(), &["changes", "head"], None), "2\n");

    // Batch multi-op tag id:- only bumps revision/changes for notes that actually change.
    success(
        home.path(),
        &["tag", "id:-", "+keep", "-draft"],
        Some(&format!("{source}\n{target_a}\n")),
    );
    assert_eq!(success(home.path(), &["changes", "head"], None), "3\n");
    let changes = success(home.path(), &["changes", "since:2"], None);
    let rows: Vec<serde_json::Value> = changes
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], source);
    assert_eq!(rows[0]["revision"], 3);

    // Repeating the same batch is an all-no-op and does not advance revision.
    success(
        home.path(),
        &["tag", "id:-", "+keep", "-draft"],
        Some(&format!("{source}\n{target_a}\n")),
    );
    assert_eq!(success(home.path(), &["changes", "head"], None), "3\n");
}

#[test]
fn read_id_stdin_empty_preserves_explicit_ids_and_validates_filters_and_storage() {
    let uninitialized = tempfile::tempdir().unwrap();
    let missing_db = run(uninitialized.path(), &["read", "id:-"], Some(""));
    assert_eq!(missing_db.status.code(), Some(3));

    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    let note_a = add(home.path(), "# Note A", &[]);
    let _note_b = add(home.path(), "# Note B", &[]);

    let bad_filter = run(home.path(), &["read", "id:-", "bogus:1"], Some(""));
    assert_eq!(bad_filter.status.code(), Some(2));

    let with_explicit = success(
        home.path(),
        &["read", &format!("id:{note_a}"), "id:-"],
        Some(""),
    );
    let records: Vec<serde_json::Value> = with_explicit
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["id"], note_a);

    let with_prefix = success(
        home.path(),
        &["read", "id:-", &format!("id:{}", &note_a[..8])],
        Some(""),
    );
    assert!(with_prefix.is_empty());
}

#[test]
fn multi_op_commands_validate_operation_lists_and_collapse_duplicate_ops() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    let source = add(home.path(), "# Source", &["tag:draft"]);
    let target = add(home.path(), "# Target", &[]);

    let invalid_cases = vec![
        vec!["tag".to_string(), source.clone()],
        vec!["link".to_string(), source.clone()],
        vec!["tag".to_string(), source.clone(), "if-rev:1".to_string()],
        vec!["link".to_string(), source.clone(), "if-rev:1".to_string()],
        vec![
            "tag".to_string(),
            source.clone(),
            "if-rev:1".to_string(),
            "+rust".to_string(),
        ],
        vec![
            "link".to_string(),
            source.clone(),
            "if-rev:1".to_string(),
            format!("+{target}"),
        ],
    ];
    for arguments in invalid_cases {
        let arguments = arguments.iter().map(String::as_str).collect::<Vec<_>>();
        let output = run(home.path(), &arguments, None);
        assert_eq!(output.status.code(), Some(2), "nt {arguments:?}");
        assert!(output.stdout.is_empty());
    }
    assert_eq!(success(home.path(), &["changes", "head"], None), "2\n");

    assert_eq!(
        success(
            home.path(),
            &["tag", &source, "+rust", "+rust", "if-rev:1"],
            None,
        ),
        format!("tagged {source} +rust +rust\n")
    );
    assert_eq!(success(home.path(), &["changes", "head"], None), "3\n");
    assert_eq!(
        success(
            home.path(),
            &[
                "link",
                &source,
                &format!("+{target}"),
                &format!("+{target}"),
                "if-rev:3",
            ],
            None,
        ),
        format!("linked {source} +{target} +{target}\n")
    );
    assert_eq!(success(home.path(), &["changes", "head"], None), "4\n");

    success(
        home.path(),
        &["tag", &source, "+rust", "+rust", "if-rev:4"],
        None,
    );
    assert_eq!(success(home.path(), &["changes", "head"], None), "4\n");
    let record: serde_json::Value = serde_json::from_str(&success(
        home.path(),
        &["read", &format!("id:{source}")],
        None,
    ))
    .unwrap();
    assert_eq!(record["tags"], serde_json::json!(["draft", "rust"]));
    assert_eq!(record["links"], serde_json::json!([target]));
}

#[test]
fn find_rejects_empty_queries_and_accepts_hyphen_terms_with_or_without_separator() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    let id = add(
        home.path(),
        "# Terms\nsqlite -wal -1 -flag error:timeout",
        &[],
    );
    let sqlite_only = add(home.path(), "# Other\nsqlite", &[]);

    for arguments in [&["find"][..], &["find", "--"][..]] {
        let output = run(home.path(), arguments, None);
        assert_eq!(output.status.code(), Some(2), "nt {arguments:?}");
        assert!(output.stdout.is_empty());
    }

    let combined = success(home.path(), &["find", "sqlite", "-wal"], None);
    assert!(combined.contains(&id));
    assert!(!combined.contains(&sqlite_only));

    for term in ["-1", "-flag"] {
        for arguments in [&["find", term][..], &["find", "--", term][..]] {
            let output = success(home.path(), arguments, None);
            assert!(output.contains(&id), "missing {id} for nt {arguments:?}");
        }
    }
    let output = success(home.path(), &["find", "--", "error:timeout"], None);
    assert!(output.contains(&id));
}

#[test]
fn list_ids_is_empty_or_canonically_ordered_and_limited() {
    let home = tempfile::tempdir().unwrap();
    success(home.path(), &["init"], None);
    assert!(success(home.path(), &["list", "ids"], None).is_empty());

    for title in ["# First", "# Second", "# Third"] {
        add(home.path(), title, &[]);
    }
    let summaries = success(home.path(), &["list", "limit:2"], None);
    let expected = summaries
        .lines()
        .map(|row| serde_json::from_str::<String>(row.split('\t').next().unwrap()).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(expected.len(), 2);
    assert_eq!(
        success(home.path(), &["list", "ids", "limit:2"], None),
        format!("{}\n", expected.join("\n"))
    );
    assert!(success(home.path(), &["list", "ids", "tag:absent"], None).is_empty());
}

fn assert_summary_row(
    row: &str,
    expected_id: &str,
    expected_collection: &str,
    expected_title: &str,
    expected_tags: &[&str],
    expected_outgoing: u64,
) {
    assert_eq!(row.lines().count(), 1);
    let cells = row.trim_end().split('\t').collect::<Vec<_>>();
    assert_eq!(cells.len(), 6);
    assert_eq!(
        serde_json::from_str::<String>(cells[0]).unwrap(),
        expected_id
    );
    let updated = serde_json::from_str::<String>(cells[1]).unwrap();
    assert_eq!(updated.len(), 20);
    assert_eq!(
        serde_json::from_str::<String>(cells[2]).unwrap(),
        expected_collection
    );
    assert_eq!(
        serde_json::from_str::<String>(cells[3]).unwrap(),
        expected_title
    );
    assert_eq!(
        serde_json::from_str::<Vec<String>>(cells[4]).unwrap(),
        expected_tags
    );
    assert_eq!(
        serde_json::from_str::<u64>(cells[5]).unwrap(),
        expected_outgoing
    );
}

fn assert_timestamp(value: &serde_json::Value) {
    assert_eq!(value.as_str().unwrap().len(), 20);
}
