use crate::error::Result;
use crate::note::{NoteId, Repository};
use crate::schema;

use super::{
    App, format_operations, parse_if_revision, parse_operations_and_revision, write_commit_output,
};

pub(super) fn link(app: &mut App<'_>, id: &str, arguments: &[String]) -> Result<()> {
    let id: NoteId = id.parse()?;
    let (operations, if_revision) =
        parse_operations_and_revision::<NoteId>(arguments, "link operation")?;
    let if_revision = parse_if_revision(if_revision)?;
    let summary = format_operations(&operations);
    let mut repository =
        Repository::from_connection(schema::open_read_write(app.database_path()?)?);
    repository.apply_link_operations(&id, &operations, if_revision)?;
    write_commit_output(app.output, format_args!("linked {id} {summary}\n"))?;
    Ok(())
}
