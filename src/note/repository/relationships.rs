use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use rusqlite::{Transaction, TransactionBehavior, params};

use super::super::{NoteId, Tag, timestamp_now};
use crate::error::{NtError, Result};

use super::changes::{ChangeOperation, record_change};
use super::store::{
    encode_ids, ensure_note_revision, ensure_notes_exist, ensure_unique, insert_changes,
    next_revision, note_pk, select_ids_with_value,
};
use super::{AddOrRemove, Repository};

impl Repository {
    #[cfg(test)]
    pub fn change_tag(
        &mut self,
        id: &NoteId,
        operation: AddOrRemove<Tag>,
        if_revision: Option<u64>,
    ) -> Result<bool> {
        self.apply_tag_operations(id, &[operation], if_revision)
    }

    pub fn apply_tag_operations(
        &mut self,
        id: &NoteId,
        operations: &[AddOrRemove<Tag>],
        if_revision: Option<u64>,
    ) -> Result<bool> {
        let collapsed = collapse_operations(operations, "tag operation")?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let pk = note_pk(&transaction, id)?;
        ensure_note_revision(&transaction, id, if_revision)?;
        let mut changed = false;
        for (tag, is_add) in collapsed {
            let affected = if is_add {
                transaction.execute(
                    "INSERT OR IGNORE INTO note_tags(note_pk, tag) VALUES (?1, ?2)",
                    params![pk, tag.as_str()],
                )?
            } else {
                transaction.execute(
                    "DELETE FROM note_tags WHERE note_pk = ?1 AND tag = ?2",
                    params![pk, tag.as_str()],
                )?
            };
            changed |= affected != 0;
        }
        touch_if_changed(&transaction, id, changed)?;
        transaction.commit()?;
        Ok(changed)
    }

    #[cfg(test)]
    pub fn change_tags(&mut self, ids: &[NoteId], operation: AddOrRemove<Tag>) -> Result<usize> {
        self.apply_tag_operations_batch(ids, &[operation])
    }

    pub fn apply_tag_operations_batch(
        &mut self,
        ids: &[NoteId],
        operations: &[AddOrRemove<Tag>],
    ) -> Result<usize> {
        let collapsed = collapse_operations(operations, "tag operation")?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure_unique(ids)?;
        let encoded_ids = encode_ids(ids);
        ensure_notes_exist(&transaction, ids, &encoded_ids)?;
        let mut all_changed = BTreeSet::new();
        for (tag, is_add) in collapsed {
            let query = if is_add {
                "SELECT notes.id
                 FROM notes
                 JOIN json_each(?1) requested ON requested.value = notes.id
                 LEFT JOIN note_tags tags ON tags.note_pk = notes.pk AND tags.tag = ?2
                 WHERE tags.note_pk IS NULL
                 ORDER BY notes.id"
            } else {
                "SELECT notes.id
                 FROM notes
                 JOIN json_each(?1) requested ON requested.value = notes.id
                 JOIN note_tags tags ON tags.note_pk = notes.pk AND tags.tag = ?2
                 ORDER BY notes.id"
            };
            let changed_ids =
                select_ids_with_value(&transaction, query, &encoded_ids, tag.as_str())?;
            if changed_ids.is_empty() {
                continue;
            }
            let encoded_changed = encode_ids(&changed_ids);
            if is_add {
                transaction.execute(
                    "INSERT INTO note_tags(note_pk, tag)
                     SELECT notes.pk, ?1
                     FROM notes
                     JOIN json_each(?2) changed ON changed.value = notes.id",
                    params![tag.as_str(), encoded_changed],
                )?;
            } else {
                transaction.execute(
                    "DELETE FROM note_tags
                     WHERE tag = ?1 AND note_pk IN (
                         SELECT notes.pk
                         FROM notes
                         JOIN json_each(?2) changed ON changed.value = notes.id
                     )",
                    params![tag.as_str(), encoded_changed],
                )?;
            }
            all_changed.extend(changed_ids);
        }
        if all_changed.is_empty() {
            transaction.commit()?;
            return Ok(0);
        }
        let changed_list: Vec<NoteId> = all_changed.into_iter().collect();
        let encoded_changed = encode_ids(&changed_list);
        let revision = next_revision(&transaction)?;
        let updated = timestamp_now()?;
        transaction.execute(
            "UPDATE notes SET updated = ?1, note_revision = ?2
             WHERE id IN (SELECT value FROM json_each(?3))",
            params![updated.as_str(), revision, encoded_changed],
        )?;
        insert_changes(
            &transaction,
            revision,
            &encoded_changed,
            ChangeOperation::Metadata,
        )?;
        transaction.commit()?;
        Ok(changed_list.len())
    }

    #[cfg(test)]
    pub fn change_link(
        &mut self,
        id: &NoteId,
        operation: AddOrRemove<NoteId>,
        if_revision: Option<u64>,
    ) -> Result<bool> {
        self.apply_link_operations(id, &[operation], if_revision)
    }

    pub fn apply_link_operations(
        &mut self,
        id: &NoteId,
        operations: &[AddOrRemove<NoteId>],
        if_revision: Option<u64>,
    ) -> Result<bool> {
        let collapsed = collapse_operations(operations, "link operation")?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let source_pk = note_pk(&transaction, id)?;
        ensure_note_revision(&transaction, id, if_revision)?;
        for operation in operations {
            let target = match operation {
                AddOrRemove::Add(target) | AddOrRemove::Remove(target) => target,
            };
            if target == id {
                return Err(NtError::SelfLink);
            }
        }
        let mut changed = false;
        for (target, is_add) in collapsed {
            let affected = if is_add {
                let target_pk = note_pk(&transaction, target)?;
                transaction.execute(
                    "INSERT OR IGNORE INTO note_links(note_pk, target_note_pk) VALUES (?1, ?2)",
                    params![source_pk, target_pk],
                )?
            } else {
                transaction.execute(
                    "DELETE FROM note_links
                     WHERE note_pk = ?1 AND target_note_pk =
                         (SELECT pk FROM notes WHERE id = ?2)",
                    params![source_pk, target.to_string()],
                )?
            };
            changed |= affected != 0;
        }
        touch_if_changed(&transaction, id, changed)?;
        transaction.commit()?;
        Ok(changed)
    }
}

fn collapse_operations<'a, T: Ord + fmt::Display>(
    operations: &'a [AddOrRemove<T>],
    field: &'static str,
) -> Result<BTreeMap<&'a T, bool>> {
    let mut collapsed = BTreeMap::new();
    for operation in operations {
        let (value, is_add) = match operation {
            AddOrRemove::Add(value) => (value, true),
            AddOrRemove::Remove(value) => (value, false),
        };
        if let Some(&previous) = collapsed.get(value)
            && previous != is_add
        {
            return Err(NtError::InvalidValue {
                field,
                value: format!("conflicting operations for {value}"),
            });
        }
        collapsed.insert(value, is_add);
    }
    Ok(collapsed)
}

fn touch_if_changed(transaction: &Transaction<'_>, id: &NoteId, changed: bool) -> Result<()> {
    if changed {
        let updated = timestamp_now()?;
        let revision = next_revision(transaction)?;
        transaction.execute(
            "UPDATE notes SET updated = ?1, note_revision = ?2 WHERE id = ?3",
            params![updated.as_str(), revision, id.to_string()],
        )?;
        record_change(transaction, revision, id, ChangeOperation::Metadata)?;
    }
    Ok(())
}
