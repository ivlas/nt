use crate::error::Result;
use crate::note::{NoteId, Repository, Tag};
use crate::schema;

use super::{
    App, format_operations, parse_if_revision, parse_operations_and_revision, stdin_ids,
    write_commit_output,
};

pub(super) fn tag(app: &mut App<'_>, id: &str, arguments: &[String]) -> Result<()> {
    let (operations, if_revision) =
        parse_operations_and_revision::<Tag>(arguments, "tag operation")?;
    let summary = format_operations(&operations);
    if id == stdin_ids::STDIN_IDS {
        stdin_ids::reject_precondition(if_revision)?;
        let ids = stdin_ids::parse(app)?;
        let mut repository =
            Repository::from_connection(schema::open_read_write(app.database_path()?)?);
        repository.apply_tag_operations_batch(&ids, &operations)?;
        write_commit_output(app.output, format_args!("tagged {} {summary}\n", ids.len()))?;
        return Ok(());
    }
    let id: NoteId = id.parse()?;
    let if_revision = parse_if_revision(if_revision)?;
    let mut repository =
        Repository::from_connection(schema::open_read_write(app.database_path()?)?);
    repository.apply_tag_operations(&id, &operations, if_revision)?;
    write_commit_output(app.output, format_args!("tagged {id} {summary}\n"))?;
    Ok(())
}
