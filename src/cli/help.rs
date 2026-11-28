use std::io::Write;

use crate::error::{NtError, Result};

pub fn print(topic: &[String], output: &mut dyn Write) -> Result<()> {
    output.write_all(topic_text(&topic.join(" "))?.as_bytes())?;
    Ok(())
}

fn topic_text(key: &str) -> Result<&'static str> {
    match key {
        "" => Ok(ROOT),
        "init" => Ok(
            "nt init\nnt init skills\n\nInitialize $HOME/.nt/nt.sqlite3, or install the bundled agent skill to $HOME/.agents/skills/nt/SKILL.md without overwriting an existing file.\n",
        ),
        "init skills" => Ok(
            "nt init skills\n\nInstall the bundled nt agent skill to $HOME/.agents/skills/nt/SKILL.md without touching storage or overwriting an existing file.\n",
        ),
        "add" => Ok(
            "nt add [metadata...] [-- body...]\n\nAdd a CommonMark note from trailing text, stdin, or $VISUAL/$EDITOR.\nMetadata: collection:<path> (default: inbox), tag:<t1,t2>, link:<id1,id2>.\nBody must begin on line 1 with '# <title>'. Prints 'saved <id>'.\n",
        ),
        "show" => Ok(
            "nt show <id>\n\nPrint the exact canonical note body for one full UUIDv7 ID with no wrapper or added newline.\n",
        ),
        "list" => Ok(
            "nt list [filter...]\nnt list ids [filter...]\nnt list tags\nnt list collections\n\nList complete note summaries, bare canonical IDs (one per line for piping to id:-), or current metadata values.\nFilters (AND): id:<prefix>, collection:<path|path/*>, tag:<tag>, links-to:<id>, linked-from:<id>, created-since:<ts>, updated-since:<ts>, not:<filter>, limit:<n>.\nRedirected output is headerless JSON-encoded TSV for summaries, bare UUIDv7 lines for ids, and JSON strings for tags/collections.\n",
        ),
        "read" => Ok(
            "nt read [filter...]\n\nStream complete notes selected by the same structured filters as nt list.\nRepeat full 36-char id:<id> expressions to OR-batch arbitrary notes, or use id:- with one full ID per stdin line (empty stdin returns 0 lines). Duplicates and missing IDs are omitted; output is ordered by updated DESC, id DESC. Redirected output is JSONL.\n",
        ),
        "changes" => Ok(
            "nt changes since:<revision>\nnt changes head\n\nStream canonical note changes (add, edit, metadata, remove) committed strictly after a global revision, or print the current global revision with 'head'. Multiple rows may share a revision; checkpoint after consuming all rows for a revision. Redirected output is JSONL.\n",
        ),
        "find" => Ok(
            "nt find <term-or-filter...> [-- terms...]\n\nSearch note summaries using literal complete FTS5 tokens (AND) and structured filters (id:, collection:<path|path/*>, tag:, links-to:, linked-from:, created-since:, updated-since:, not:, limit:).\nUse '--' before terms containing colons so they are treated literally; hyphen-prefixed terms work with or without it. No prefix, fuzzy, or negated search terms. Redirected output is headerless JSON-encoded TSV.\n",
        ),
        "rm" => Ok(
            "nt rm <id...>\nnt rm id:-\n\nRemove one or more notes atomically and clean up incoming/outgoing links. id:- reads one canonical UUIDv7 per stdin line. Prints 'removed <count>'.\n",
        ),
        "edit" => Ok(
            "nt edit <id> [if-rev:<revision>] [-- body...]\n\nReplace a complete note body from trailing text, stdin, or $VISUAL/$EDITOR.\nBody must begin on line 1 with '# <title>'. Use if-rev:<n> to reject stale mutations (exit 4). Prints 'updated <id>'.\n",
        ),
        "move" => Ok(
            "nt move <id> <collection> [if-rev:<revision>]\nnt move id:- <collection>\n\nMove one note, or an atomic stdin batch of canonical IDs, to one collection. Use if-rev:<n> only for a single note. Prints 'moved <id|count> <collection>'.\n",
        ),
        "tag" => Ok(
            "nt tag <id> <+tag|-tag>... [if-rev:<revision>]\nnt tag id:- <+tag|-tag>...\n\nApply one or more tag operations atomically to a single note or an stdin batch of canonical IDs. Use if-rev:<n> only for a single note. Prints 'tagged <id|count> <ops...>'.\n",
        ),
        "link" => Ok(
            "nt link <id> <+id|-id>... [if-rev:<revision>]\n\nApply one or more directional note link operations atomically (no self-links; +<id> requires target to exist). Use if-rev:<n> to reject stale mutations. Prints 'linked <id> <ops...>'.\n",
        ),
        "help" => Ok(
            "nt help [command...]\n\nShow command help. Exit codes: 0 ok, 1 operational error, 2 invalid input, 3 missing db or note, 4 retryable conflict/busy.\n",
        ),
        _ => Err(NtError::UnknownHelpTopic(key.to_string())),
    }
}

const ROOT: &str = r#"nt

Local, agent-first CommonMark notes.

Usage:
  nt <command> [args...]

Commands:
  init [skills]                          initialize canonical storage or agent skills
  add [metadata...] [-- body...]         add a CommonMark note
  show <id>                              print one exact body
  list [filter...]|ids|tags|collections  list summaries, IDs, or metadata values
  read [filter...]                       stream complete notes
  changes since:<revision>|head          stream changes or print current revision
  find <term-or-filter...> [-- terms...] search note summaries
  rm <id...>|id:-                        remove notes atomically
  edit <id> [if-rev:<n>] [-- body...]    replace one body
  move <id> <collection> [if-rev:<n>]    move one note
  move id:- <collection>                 move an stdin batch
  tag <id> <+tag|-tag>... [if-rev:<n>]   change tags atomically
  tag id:- <+tag|-tag>...                change tags for an stdin batch
  link <id> <+id|-id>... [if-rev:<n>]    change directional links atomically
  help [command...]                      show command help
"#;

#[cfg(test)]
mod tests {
    use super::{ROOT, topic_text};
    use crate::error::NtError;

    #[test]
    fn root_lists_only_clean_sheet_commands() {
        for command in [
            "init",
            "init skills",
            "add",
            "show",
            "list",
            "read",
            "changes",
            "find",
            "rm",
            "edit",
            "move",
            "tag",
            "link",
        ] {
            if !command.contains(' ') {
                assert!(ROOT.contains(command));
            }
            assert!(topic_text(command).is_ok());
        }
        for removed in ["memory", "todo", "agenda", "vault", "export", "update"] {
            assert!(!ROOT.contains(removed));
        }
    }

    #[test]
    fn unknown_topics_are_errors() {
        assert!(matches!(
            topic_text("search"),
            Err(NtError::UnknownHelpTopic(topic)) if topic == "search"
        ));
    }
}
