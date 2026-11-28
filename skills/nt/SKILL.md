---
name: nt
description: Capture, search, read, organize, link, and incrementally sync CommonMark notes with the local nt CLI.
---

# nt

`nt` is a local, flagless, configless CLI for CommonMark notes backed by SQLite (`$HOME/.nt/nt.sqlite3`).

## Core Rules

- **Ask for user approval before any mutation** (`init`, `add`, `edit`, `move`, `tag`, `link`, `rm`).
- **Flagless CLI:** Never pass `-h`, `--help`, `-V`, `--version`, or `--flag`. Use `nt help [command]`.
- **Never hang on an editor:** Always pass note bodies via stdin or trailing `-- body...` arguments for `add` and `edit`. Calling either without stdin or `-- body...` attempts to launch `$VISUAL`/`$EDITOR`. Never supply both non-empty stdin and `-- body...`.
- **Mandatory H1 title:** Every note body must begin on line 1 with `# <non-empty title>` (no leading blank line). CRLF is normalized to LF.
- **Canonical values:**
  - IDs are lowercase 36-char UUIDv7 strings. Exact commands (`show`, `edit`, `move`, `tag`, `link`, `rm`) require full IDs.
  - Collections are lowercase paths (`a-z`, `0-9`, `_`, `-`, separated by `/`); default is `inbox`.
  - Tags are lowercase (`a-z`, `0-9`, `_`, `-`).
  - Timestamps are UTC seconds: `YYYY-MM-DDTHH:MM:SSZ`.

## Cheap Discovery First (Save Tokens)

Always inspect metadata and compact summaries before loading full bodies:

```sh
nt list tags
nt list collections
nt list limit:50
nt list collection:work/nt tag:rust not:tag:archived limit:50
nt find 'sqlite wal' tag:rust limit:20
```

When stdout is piped/redirected, `list` and `find` stream headerless **JSON-encoded TSV** (one physical line per note):

```text
"<id>"\t"<updated>"\t"<collection>"\t"<title>"\t["tag1","tag2"]\t<outgoing_count>
```

Because fields are JSON-encoded, decode IDs before piping them back into `nt` (naive `cut -f1` leaves surrounding quotes):

```sh
nt find sqlite tag:rust | jq -Rr 'split("\t")[0] | fromjson' | nt read id:-
```

Redirected `list`, `find`, `read`, and `changes` stream rows and exit `0` cleanly when a downstream pipe closes early (e.g. `| head -n 20`), though SQL-backed `limit:<n>` is preferred.

## Reading & Batching

- **One exact body (raw CommonMark, no wrapper):**
  ```sh
  nt show <id>
  ```
- **Complete filtered notes (JSONL when redirected):**
  ```sh
  nt read collection:work/nt limit:20
  ```
  Each JSONL object has `id`, `created`, `updated`, `revision`, `collection`, `title`, `tags`, `links`, and `body`.
- **Arbitrary-ID OR-batching:** Repeating full 36-char `id:<uuid>` arguments in `nt read` combines them with **OR** (while still ANDing any other filters like `tag:` or `collection:`). Duplicates collapse, missing IDs are omitted, and output stays in `updated DESC, id DESC` order:
  ```sh
  nt read id:<id1> id:<id2> id:<id3>
  ```
- **Large ID batches via stdin (`id:-`):** One full canonical UUID per line avoids OS argv limits and composes with other filters:
  ```sh
  printf '%s\n' "$ID1" "$ID2" | nt read id:-
  ```

## Query Filters & Tricks

Supported filters in `list`, `read`, and `find` (all combined with AND):

| Filter | Meaning |
| --- | --- |
| `id:<prefix>` | Index-backed UUIDv7 prefix match (include hyphens where reached) |
| `collection:<path>` | Exact collection match |
| `tag:<tag>` | Has tag |
| `links-to:<target-id>` | Backlinks: notes pointing to `<target-id>` |
| `linked-from:<source-id>` | Outgoing targets: notes pointed to by `<source-id>` |
| `created-since:<ts>` | `created >= <ts>` (inclusive) |
| `updated-since:<ts>` | `updated >= <ts>` (inclusive) |
| `not:<filter>` | Negates one structured filter (not `limit:` or search terms) |
| `limit:<n>` | Explicit positive integer bound (non-repeatable) |

- **Half-open date ranges `[start, end)` using `not:`:**
  ```sh
  nt list created-since:2026-10-01T00:00:00Z not:created-since:2026-11-01T00:00:00Z
  ```
- **Lexical search (`nt find`) behavior:**
  - Terms are literal complete tokens joined by `AND`.
  - No fuzzy matching, no relevance ranking, and **no prefix/substring matching** (`owner` does not match `ownership`).
  - Punctuation splits tokens (`ownership-borrow` searches `ownership` AND `borrow`).
  - Latin diacritics fold (`cafe` matches `café`).

## Capturing & Mutating Notes

- **Add a note** (`collection:` defaults to `inbox`; `tag:` and `link:` accept comma-separated sets; link targets must already exist):
  ```sh
  printf '%s\n' '# Decision' '' 'Use SQLite WAL.' | nt add collection:work/nt tag:rust,sqlite link:<target-id>
  nt add tag:quick -- '# One-liner title'
  ```
- **Single-note mutations** (prefer passing `if-rev:<revision>` from `nt read` to prevent overwriting concurrent changes):
  ```sh
  printf '%s\n' '# Updated' '' 'New body.' | nt edit <id> if-rev:<rev>
  nt move <id> work/archive if-rev:<rev>
  nt tag <id> +reviewed if-rev:<rev>
  nt tag <id> -draft if-rev:<rev>
  nt link <id> +<target-id> if-rev:<rev>
  nt link <id> -<target-id> if-rev:<rev>
  nt rm <id1> <id2>
  ```
- **Atomic batch mutations via `id:-`** (`move`, `tag`, `rm` only — not `link`):
  ```sh
  nt list collection:inbox tag:done | jq -Rr 'split("\t")[0] | fromjson' | nt move id:- archive
  printf '%s\n' "$ID1" "$ID2" | nt tag id:- +reviewed
  printf '%s\n' "$ID1" "$ID2" | nt rm id:-
  ```
  Batch `id:-` runs in one transaction with one shared revision, skips already-matching notes without touching them, and rolls back if any ID is invalid, missing, or duplicated. Empty stdin, blank lines, and `if-rev:` are rejected with `id:-`.
- **Idempotency:** Re-applying an existing collection, tag, or link (or removing an absent tag/link) is a no-op that does not bump revisions or timestamps. Self-links are rejected.

## Incremental Sync (`nt changes`)

```sh
nt changes since:0
```

Streams JSONL `{revision, operation, id}` (`operation` is `add`, `edit`, `metadata`, or `remove`) committed strictly after `<revision>`. Multiple rows can share one revision (batch mutations, or removing a note that had backlinks—which also emits `metadata` for surviving source notes). Consume all rows for a revision before checkpointing it.

## Exit Codes

- `0` — Success (including clean early pipe close).
- `1` — Operational/storage/IO error.
- `2` — Invalid input, syntax, or validation error (fix arguments; do not retry unchanged).
- `3` — Missing database (`nt init` needed) or note not found.
- `4` — Retryable conflict (`DatabaseBusy`, `ConcurrentEdit`, or `RevisionConflict` from `if-rev:`). Re-read and retry.
