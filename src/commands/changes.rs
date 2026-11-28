use crate::cli::output::write_stream;
use crate::cli::rendering::print_changes;
use crate::error::{NtError, Result};
use crate::note::Repository;
use crate::schema;

use super::App;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ChangesTarget {
    Head,
    Since(u64),
}

pub(super) fn changes(app: &mut App<'_>, cursor: &str) -> Result<()> {
    match parse_target(cursor)? {
        ChangesTarget::Head => {
            let repository =
                Repository::from_connection(schema::open_read_only(app.database_path()?)?);
            let revision = repository.current_revision()?;
            if app.output_is_terminal {
                writeln!(app.output, "{revision}")?;
                app.output.flush()?;
                Ok(())
            } else {
                write_stream(app.output, |output| {
                    writeln!(output, "{revision}")?;
                    Ok(())
                })
            }
        }
        ChangesTarget::Since(revision) => {
            let repository =
                Repository::from_connection(schema::open_read_only(app.database_path()?)?);
            print_changes(&repository, revision, app.output, app.output_is_terminal)
        }
    }
}

fn parse_target(cursor: &str) -> Result<ChangesTarget> {
    if cursor == "head" {
        return Ok(ChangesTarget::Head);
    }
    parse_cursor(cursor).map(ChangesTarget::Since)
}

fn parse_cursor(cursor: &str) -> Result<u64> {
    let Some(value) = cursor.strip_prefix("since:") else {
        return invalid_cursor(cursor);
    };
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return invalid_cursor(cursor);
    }
    let revision = value.parse::<u64>().map_err(|_| NtError::InvalidValue {
        field: "changes cursor",
        value: cursor.to_string(),
    })?;
    if i64::try_from(revision).is_err() {
        return invalid_cursor(cursor);
    }
    Ok(revision)
}

fn invalid_cursor<T>(cursor: &str) -> Result<T> {
    Err(NtError::InvalidValue {
        field: "changes cursor",
        value: cursor.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use std::io::{self, Cursor, Write};

    use super::{ChangesTarget, changes, parse_cursor, parse_target};
    use crate::app::App;
    use crate::cli::input::Input;
    use crate::schema;

    struct BrokenPipeWriter;

    impl Write for BrokenPipeWriter {
        fn write(&mut self, _buffer: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn cursor_is_an_exclusive_nonnegative_revision() {
        assert_eq!(parse_cursor("since:0").unwrap(), 0);
        assert_eq!(parse_cursor("since:42").unwrap(), 42);
        assert_eq!(parse_target("head").unwrap(), ChangesTarget::Head);
        assert_eq!(parse_target("since:7").unwrap(), ChangesTarget::Since(7));
        for invalid in ["0", "since:", "since:-1", "since:+1", "after:1", "latest"] {
            assert!(parse_target(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn redirected_changes_head_ignores_broken_pipe() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("nt.sqlite3");
        schema::initialize_at(&db_path).unwrap();

        let mut stdin = Cursor::new("");
        let mut editor = |_| unreachable!();
        let mut output = BrokenPipeWriter;
        let mut app = App::new(
            Some(db_path),
            Input::new(&mut stdin, false, &mut editor),
            &mut output,
            false,
        );
        changes(&mut app, "head").unwrap();
    }
}
