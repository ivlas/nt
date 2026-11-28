use std::io::{self, BufRead, BufReader, BufWriter, Seek, Write};

use unicode_width::UnicodeWidthStr;

use super::output::write_stream;
use crate::error::{NtError, Result, StoredNoteContext};
use crate::note::{Change, Note, NoteQuery, NoteSummary, Repository};

const NOTE_HEADERS: [&str; 6] = ["id", "updated", "collection", "title", "tags", "outgoing"];

pub(crate) fn print_note_ids(
    repository: &Repository,
    query: &NoteQuery,
    output: &mut dyn Write,
    output_is_terminal: bool,
) -> Result<()> {
    if output_is_terminal {
        let mut output = BufWriter::new(output);
        output.write_all(b"id\n")?;
        repository.visit_note_ids(query, |id| {
            writeln!(output, "{id}")?;
            Ok(())
        })?;
        output.flush()?;
    } else {
        write_stream(output, |output| {
            repository.visit_note_ids(query, |id| {
                writeln!(output, "{id}")?;
                Ok(())
            })
        })?;
    }
    Ok(())
}

pub(crate) fn print_notes(
    repository: &Repository,
    query: &NoteQuery,
    output: &mut dyn Write,
    output_is_terminal: bool,
) -> Result<()> {
    if output_is_terminal {
        let mut output = BufWriter::new(output);
        write_spooled_table(&mut output, NOTE_HEADERS, |write_row| {
            repository.visit_note_summaries(query, |note| write_row(note_row(&note)))
        })?;
        output.flush()?;
    } else {
        write_stream(output, |output| {
            repository.visit_note_summaries(query, |note| print_redirected(output, &note))
        })?;
    }
    Ok(())
}

pub(crate) fn print_full_notes(
    repository: &Repository,
    query: &NoteQuery,
    output: &mut dyn Write,
    output_is_terminal: bool,
) -> Result<()> {
    if output_is_terminal {
        let mut output = BufWriter::new(output);
        let mut first = true;
        repository.visit_notes(query, |note| {
            if !first {
                output.write_all(b"\n")?;
            }
            first = false;
            print_full_note_tty(&mut output, &note)
        })?;
        output.flush()?;
    } else {
        write_stream(output, |output| {
            repository.visit_notes(query, |note| print_full_note_json(output, &note))
        })?;
    }
    Ok(())
}

pub(crate) fn print_changes(
    repository: &Repository,
    revision: u64,
    output: &mut dyn Write,
    output_is_terminal: bool,
) -> Result<()> {
    if output_is_terminal {
        let mut output = BufWriter::new(output);
        write_spooled_table(&mut output, ["revision", "operation", "id"], |write_row| {
            repository.visit_changes_since(revision, |change| write_row(change_row(&change)))
        })?;
        output.flush()?;
    } else {
        write_stream(output, |output| {
            repository.visit_changes_since(revision, |change| print_change_json(output, &change))
        })?;
    }
    Ok(())
}

fn change_row(change: &Change) -> [String; 3] {
    [
        change.revision().to_string(),
        change.operation().to_string(),
        change.note_id().to_string(),
    ]
}

fn print_change_json(output: &mut (impl Write + ?Sized), change: &Change) -> Result<()> {
    output.write_all(b"{\"revision\":")?;
    serde_json::to_writer(&mut *output, &change.revision())?;
    output.write_all(b",\"operation\":")?;
    serde_json::to_writer(&mut *output, change.operation().as_str())?;
    output.write_all(b",\"id\":")?;
    serde_json::to_writer(&mut *output, &change.note_id().to_string())?;
    output.write_all(b"}\n")?;
    Ok(())
}

fn print_full_note_json(output: &mut (impl Write + ?Sized), note: &Note) -> Result<()> {
    output.write_all(b"{\"id\":")?;
    serde_json::to_writer(&mut *output, &note.id().to_string())?;
    output.write_all(b",\"created\":")?;
    serde_json::to_writer(&mut *output, note.created().as_str())?;
    output.write_all(b",\"updated\":")?;
    serde_json::to_writer(&mut *output, note.updated().as_str())?;
    output.write_all(b",\"revision\":")?;
    serde_json::to_writer(&mut *output, &note.revision())?;
    output.write_all(b",\"collection\":")?;
    serde_json::to_writer(&mut *output, note.collection().as_str())?;
    output.write_all(b",\"title\":")?;
    serde_json::to_writer(&mut *output, note.title())?;
    output.write_all(b",\"tags\":[")?;
    for (index, tag) in note.tags().iter().enumerate() {
        if index != 0 {
            output.write_all(b",")?;
        }
        serde_json::to_writer(&mut *output, tag.as_str())?;
    }
    output.write_all(b"],\"links\":[")?;
    for (index, link) in note.links().iter().enumerate() {
        if index != 0 {
            output.write_all(b",")?;
        }
        serde_json::to_writer(&mut *output, &link.to_string())?;
    }
    output.write_all(b"],\"body\":")?;
    serde_json::to_writer(&mut *output, note.body())?;
    output.write_all(b"}\n")?;
    Ok(())
}

fn print_full_note_tty(output: &mut impl Write, note: &Note) -> Result<()> {
    writeln!(output, "id: {}", note.id())?;
    writeln!(output, "created: {}", note.created())?;
    writeln!(output, "updated: {}", note.updated())?;
    writeln!(output, "revision: {}", note.revision())?;
    writeln!(output, "collection: {}", note.collection())?;
    writeln!(output, "title: {}", escape_terminal_controls(note.title()))?;
    writeln!(
        output,
        "tags: {}",
        note.tags()
            .iter()
            .map(|tag| tag.as_str())
            .collect::<Vec<_>>()
            .join(",")
    )?;
    writeln!(
        output,
        "links: {}",
        note.links()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",")
    )?;
    output.write_all(b"body:\n")?;
    output.write_all(note.body().as_bytes())?;
    if !note.body().ends_with('\n') {
        output.write_all(b"\n")?;
    }
    Ok(())
}

fn note_row(note: &NoteSummary) -> [String; 6] {
    let tags = note
        .tags()
        .iter()
        .map(|tag| tag.as_str())
        .collect::<Vec<_>>()
        .join(",");
    [
        note.id().to_string(),
        note.updated().to_string(),
        note.collection().to_string(),
        escape_terminal_controls(note.title()),
        tags,
        note.outgoing().to_string(),
    ]
}

fn escape_terminal_controls(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        if character.is_control() {
            escaped.extend(character.escape_default());
        } else {
            escaped.push(character);
        }
    }
    escaped
}

fn print_redirected(output: &mut (impl Write + ?Sized), note: &NoteSummary) -> Result<()> {
    let tags = note
        .tags()
        .iter()
        .map(|tag| tag.as_str())
        .collect::<Vec<_>>();
    writeln!(
        output,
        "{}\t{}\t{}\t{}\t{}\t{}",
        serde_json::to_string(&note.id().to_string())?,
        serde_json::to_string(note.updated().as_str())?,
        serde_json::to_string(note.collection().as_str())?,
        serde_json::to_string(note.title())?,
        serde_json::to_string(&tags)?,
        serde_json::to_string(&note.outgoing())?,
    )?;
    Ok(())
}

fn write_spooled_table<const N: usize>(
    output: &mut impl Write,
    headers: [&str; N],
    produce: impl FnOnce(&mut dyn FnMut([String; N]) -> Result<()>) -> Result<()>,
) -> Result<()> {
    let mut spool = tempfile::tempfile()?;
    let mut widths = headers.map(display_width);
    {
        let mut spool_output = BufWriter::new(&mut spool);
        {
            let mut write_row = |row: [String; N]| {
                for (column, cell) in row.iter().enumerate() {
                    widths[column] = widths[column].max(display_width(cell));
                }
                writeln!(spool_output, "{}", serde_json::to_string(row.as_slice())?)?;
                Ok(())
            };
            produce(&mut write_row)?;
        }
        spool_output.flush()?;
    }
    spool.rewind()?;

    write_table_row(output, headers, &widths)?;
    for line in BufReader::new(spool).lines() {
        let row = decode_spooled_row(&line?)?;
        write_table_row(output, row.each_ref().map(String::as_str), &widths)?;
    }
    Ok(())
}

fn decode_spooled_row<const N: usize>(line: &str) -> Result<[String; N]> {
    serde_json::from_str::<Vec<String>>(line)?
        .try_into()
        .map_err(|_| NtError::invalid_stored(StoredNoteContext::new(None, None), "spooled row"))
}

fn write_table_row<const N: usize>(
    output: &mut impl Write,
    cells: [&str; N],
    widths: &[usize; N],
) -> io::Result<()> {
    const SPACES: [u8; 64] = [b' '; 64];

    for (column, cell) in cells.iter().enumerate() {
        output.write_all(cell.as_bytes())?;
        if column + 1 < N {
            let mut padding = widths[column] - display_width(cell) + 2;
            while padding > 0 {
                let chunk = padding.min(SPACES.len());
                output.write_all(&SPACES[..chunk])?;
                padding -= chunk;
            }
        }
    }
    output.write_all(b"\n")
}

pub(crate) fn print_values<T: AsRef<str>>(
    output: &mut dyn Write,
    output_is_terminal: bool,
    header: &str,
    values: Vec<T>,
) -> Result<()> {
    if output_is_terminal {
        let rows = values
            .iter()
            .map(|value| [value.as_ref().to_string()])
            .collect::<Vec<_>>();
        output.write_all(format_table([header], &rows).as_bytes())?;
    } else {
        write_stream(output, |output| {
            for value in values {
                let encoded = serde_json::to_string(value.as_ref())?;
                writeln!(output, "{encoded}")?;
            }
            Ok(())
        })?;
    }
    Ok(())
}

fn format_table<const N: usize>(headers: [&str; N], rows: &[[String; N]]) -> String {
    let widths = std::array::from_fn(|column| {
        rows.iter()
            .map(|row| display_width(&row[column]))
            .chain([display_width(headers[column])])
            .max()
            .unwrap_or_default()
    });
    let mut output = String::new();
    append_row(&mut output, headers, &widths);
    for row in rows {
        append_row(&mut output, row.each_ref().map(String::as_str), &widths);
    }
    output
}

fn append_row<const N: usize>(output: &mut String, cells: [&str; N], widths: &[usize; N]) {
    for (column, cell) in cells.iter().enumerate() {
        output.push_str(cell);
        if column + 1 < N {
            let padding = widths[column] - display_width(cell) + 2;
            output.extend(std::iter::repeat_n(' ', padding));
        }
    }
    output.push('\n');
}

fn display_width(value: &str) -> usize {
    UnicodeWidthStr::width(value)
}

#[cfg(test)]
mod tests {
    use std::io::{self, Write};

    use rusqlite::Connection;

    use super::{
        decode_spooled_row, display_width, escape_terminal_controls, format_table, print_values,
        write_spooled_table,
    };
    use crate::error::NtError;
    use crate::note::{NoteQuery, Repository};

    #[test]
    fn tty_tables_include_headers_and_align_columns() {
        let rows = [
            ["1".to_string(), "inbox".to_string(), "Short".to_string()],
            [
                "22".to_string(),
                "work/project".to_string(),
                "Longer".to_string(),
            ],
        ];

        assert_eq!(
            format_table(["id", "collection", "title"], &rows),
            "id  collection    title\n1   inbox         Short\n22  work/project  Longer\n"
        );
    }

    #[test]
    fn empty_tty_tables_still_include_headers() {
        assert_eq!(format_table(["tag"], &[]), "tag\n");
    }

    #[test]
    fn tty_tables_use_unicode_display_width() {
        assert_eq!(display_width("界"), 2);
        assert_eq!(display_width("e\u{301}"), 1);
        assert_eq!(display_width("🙂"), 2);

        let rows = [
            ["界".to_string(), "wide".to_string()],
            ["e\u{301}".to_string(), "combining".to_string()],
            ["🙂".to_string(), "emoji".to_string()],
        ];
        assert_eq!(
            format_table(["v", "kind"], &rows),
            "v   kind\n界  wide\ne\u{301}   combining\n🙂  emoji\n"
        );
    }

    #[test]
    fn tty_titles_escape_controls_without_escaping_unicode() {
        let escaped = escape_terminal_controls("A\tB\u{1b}]界");

        assert_eq!(escaped, r"A\tB\u{1b}]界");
        assert!(!escaped.chars().any(char::is_control));
    }

    #[test]
    fn spooled_tables_preserve_tty_alignment() {
        let rows = [
            ["1".to_string(), "inbox".to_string(), "Café".to_string()],
            [
                "22".to_string(),
                "work/project".to_string(),
                "Longer".to_string(),
            ],
        ];
        let mut output = Vec::new();

        write_spooled_table(&mut output, ["id", "collection", "title"], |write_row| {
            for row in &rows {
                write_row(row.clone())?;
            }
            Ok(())
        })
        .unwrap();

        assert_eq!(
            String::from_utf8(output).unwrap(),
            format_table(["id", "collection", "title"], &rows)
        );
    }

    #[test]
    fn spooled_tables_handle_large_streams_without_collecting_output() {
        let mut output = CountingWriter::default();

        write_spooled_table(&mut output, ["value"], |write_row| {
            for index in 0..10_000 {
                write_row([format!("row {index}")])?;
            }
            Ok(())
        })
        .unwrap();

        assert!(output.bytes > 80_000);
    }

    #[test]
    fn malformed_spooled_column_counts_return_stored_data_errors() {
        let error = decode_spooled_row::<2>(r#"["only one"]"#).unwrap_err();

        assert!(matches!(
            error,
            NtError::InvalidStoredNote {
                field: "spooled row",
                ..
            }
        ));
    }

    #[test]
    fn redirected_inventories_ignore_broken_pipes() {
        print_values(
            &mut BrokenPipeWriter,
            false,
            "tag",
            vec!["rust".to_string()],
        )
        .unwrap();
    }

    #[test]
    fn note_ids_render_tty_header_and_ignore_redirected_broken_pipes() {
        let connection = Connection::open_in_memory().unwrap();
        for object in crate::note::schema::OBJECTS {
            connection.execute_batch(object.sql).unwrap();
        }
        connection
            .execute_batch(
                "INSERT INTO notes(
                     id, collection, body, title, created, updated, note_revision
                 ) VALUES (
                     '018fbe0a-6c00-7000-8000-000000000001',
                     'work/nt', '# Golden note', 'Golden note',
                     '2026-08-22T12:34:56Z', '2026-08-22T12:34:56Z', 1
                 );",
            )
            .unwrap();
        let repository = Repository::from_connection(connection);

        let mut tty = Vec::new();
        super::print_note_ids(&repository, &NoteQuery::default(), &mut tty, true).unwrap();
        assert_eq!(
            String::from_utf8(tty).unwrap(),
            "id\n018fbe0a-6c00-7000-8000-000000000001\n"
        );

        super::print_note_ids(
            &repository,
            &NoteQuery::default(),
            &mut BrokenPipeWriter,
            false,
        )
        .unwrap();
    }

    #[test]
    fn note_output_matches_redirected_and_tty_goldens() {
        let connection = Connection::open_in_memory().unwrap();
        for object in crate::note::schema::OBJECTS {
            connection.execute_batch(object.sql).unwrap();
        }
        connection
            .execute_batch(
                "INSERT INTO notes(
                     id, collection, body, title, created, updated, note_revision
                 ) VALUES (
                     '018fbe0a-6c00-7000-8000-000000000001',
                     'work/nt', '# Golden note', 'Golden note',
                     '2026-08-22T12:34:56Z', '2026-08-22T12:34:56Z', 1
                 );
                 INSERT INTO note_tags(note_pk, tag) VALUES (1, 'rust'), (1, 'sqlite');",
            )
            .unwrap();
        let repository = Repository::from_connection(connection);

        let mut redirected = Vec::new();
        super::print_notes(&repository, &NoteQuery::default(), &mut redirected, false).unwrap();
        assert_eq!(
            redirected,
            include_bytes!("../../tests/fixtures/note-redirected.txt")
        );

        let mut tty = Vec::new();
        super::print_notes(&repository, &NoteQuery::default(), &mut tty, true).unwrap();
        assert_eq!(tty, include_bytes!("../../tests/fixtures/note-tty.txt"));

        let mut full_redirected = Vec::new();
        super::print_full_notes(
            &repository,
            &NoteQuery::default(),
            &mut full_redirected,
            false,
        )
        .unwrap();
        assert_eq!(
            full_redirected,
            include_bytes!("../../tests/fixtures/read-redirected.txt")
        );

        let mut full_tty = Vec::new();
        super::print_full_notes(&repository, &NoteQuery::default(), &mut full_tty, true).unwrap();
        assert_eq!(
            String::from_utf8(full_tty).unwrap(),
            "id: 018fbe0a-6c00-7000-8000-000000000001\n\
             created: 2026-08-22T12:34:56Z\n\
             updated: 2026-08-22T12:34:56Z\n\
             revision: 1\n\
             collection: work/nt\n\
             title: Golden note\n\
             tags: rust,sqlite\n\
             links: \n\
             body:\n\
             # Golden note\n"
        );
    }

    #[derive(Default)]
    struct CountingWriter {
        bytes: usize,
    }

    struct BrokenPipeWriter;

    impl Write for CountingWriter {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            self.bytes += buffer.len();
            Ok(buffer.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Write for BrokenPipeWriter {
        fn write(&mut self, _buffer: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed pipe"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
}
