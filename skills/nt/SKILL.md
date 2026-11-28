---
name: nt
description: Capture, search, read, organize, link, and incrementally sync CommonMark notes with the local nt CLI.
---

# nt

`nt` is a local, flagless, configless CLI for CommonMark notes backed by SQLite (`$HOME/.nt/nt.sqlite3`).

## Core Rules

- **Require user approval before any mutation** (`init`, `add`, `edit`, `move`, `tag`, `link`, `rm`).
- **Flagless CLI:** Never pass `-h`, `--help`, `-V`, `--version`, or `--flag`. Use `nt help [command]`.
- **Never hang on an editor:** Always supply note bodies via stdin or `-- body...` for `add` and `edit`. Calling either without stdin or `-- body...` tries to launch `$VISUAL`/`$EDITOR`. Never supply both non-empty stdin and `-- body...` (exit `2`).
- **Mandatory H1 title:** Every body must begin on line 1 with `# <non-empty title>` (no leading blank line). CRLF/CR normalize to LF; all other bytes are preserved verbatim.
- **Plain CommonMark only:** Do not invent YAML frontmatter or `[[wiki-links]]`. Represent bookmarks, tasks, imported docs, and summaries as ordinary notes using `collection:`, `tag:`, and `nt link`.
- **Canonical values:**
  - IDs: lowercase 36-char UUIDv7. Exact commands (`show`, `edit`, `move`, `tag`, `link`, `rm`) require full IDs.
  - Collections: lowercase `a-z`, `0-9`, `_`, `-` segments joined by `/`; default is `inbox`.
  - Tags: lowercase `a-z`, `0-9`, `_`, `-`.
  - Timestamps: UTC seconds (`YYYY-MM-DDTHH:MM:SSZ`).
- **Isolated / workspace stores:** `nt` has no `--db` flag, but resolves `$HOME/.nt/nt.sqlite3` (requiring an **absolute** `HOME`). Use `HOME=/abs/path nt ...` for isolated sandboxes or project-scoped stores.

## Cheap Discovery First (Save Tokens)

Inspect taxonomy and compact summaries before loading full note bodies:

```sh
nt list tags
nt list collections
nt list limit:50
nt list collection:work/nt tag:rust not:tag:archived limit:50
nt find 'sqlite wal' tag:rust limit:20
```

When stdout is piped/redirected:
- `list tags` / `list collections` emit one JSON string per line.
- `list` / `find` stream headerless **JSON-encoded TSV** (one physical line per note):
  ```text
  "<id>"\t"<updated>"\t"<collection>"\t"<title>"\t["tag1","tag2"]\t<outgoing_count>
  ```
- **Decode TSV fields before piping back to `nt`** (naive `cut -f1` leaves quotes around the UUID, which `nt` rejects).
- **Guard against empty stdin before `id:-`** (`id:-` exits `2` on empty input):

```sh
ids=$(nt find sqlite tag:rust | jq -Rr 'split("\t")[0] | fromjson')
[ -n "$ids" ] && printf '%s\n' "$ids" | nt read id:-
```

Redirected `list`, `find`, `read`, and `changes` stream rows and exit `0` cleanly on early pipe close (e.g. `| head -n 20`), though SQL-backed `limit:<n>` is preferred.

## Reading & Batching

- **One exact body (raw CommonMark, no wrapper, no added trailing newline):**
  ```sh
  nt show <id>
  ```
- **Complete filtered notes (JSONL when redirected):**
  ```sh
  nt read collection:work/nt limit:20
  ```
  Fields: `id`, `created`, `updated`, `revision`, `collection`, `title`, `tags`, `links`, `body`.
- **Arbitrary-ID OR-batching:** Repeating full 36-char `id:<uuid>` in `nt read` combines them with **OR** (and still ANDs other filters like `tag:` or `collection:`). Duplicates collapse, missing IDs are silently omitted, and order stays `updated DESC, id DESC`:
  ```sh
  nt read id:<id1> id:<id2> id:<id3>
  ```
  (Shorter `id:<prefix>` values remain normal AND filters.)
- **Large read batches via `id:-`:** One full UUID per stdin line avoids OS argv limits and composes with other filters (`nt read id:- tag:rust limit:50`).

## Query Filters & Lexical Gotchas

Supported filters in `list`, `read`, and `find` (combined with AND):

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
- **`nt find` lexical rules & the `:` trap:**
  - Any token with lowercase ASCII letters/`-` before `:` (e.g. `https://example.com`, `error:timeout`, `title:storage`) is parsed as a **filter** and fails with exit `2`. Split on `:` and search alphanumeric tokens instead (`nt find example com`, `nt find error timeout`).
  - Terms are literal complete tokens joined by `AND`: no fuzzy search, no relevance ranking, and **no prefix/substring matching** (`owner` does not match `ownership`).
  - Punctuation splits tokens (`ownership-borrow` searches `ownership` AND `borrow`); Latin diacritics fold (`cafe` matches `café`).

## Capturing & Mutating Notes

- **Add a note** (`collection:` defaults to `inbox` and cannot repeat; `tag:` and `link:` accept comma-separated sets; link targets must already exist):
  ```sh
  # Multiline via stdin (heredoc or printf):
  id=$(nt add collection:work/nt tag:rust,sqlite link:<target-id> <<'EOF' | cut -d' ' -f2
  # Storage decision

  Use SQLite WAL mode.
  EOF
  )

  # One-liner via trailing args (joined with a single space, no trailing newline):
  nt add tag:quick -- '# Quick note'
  ```
- **Single-note mutations (use `if-rev:<revision>` from `nt read` to prevent lost updates):**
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
  ids=$(nt list collection:inbox tag:done | jq -Rr 'split("\t")[0] | fromjson')
  [ -n "$ids" ] && printf '%s\n' "$ids" | nt move id:- archive
  ```
  - Runs in one transaction with one shared revision; skips already-matching notes without touching them.
  - Unlike `read id:-`, any missing, invalid, or duplicate ID rolls back the entire batch; empty stdin, blank lines, and `if-rev:` are rejected.
- **No-op & link semantics:**
  - `edit` with an identical body (after CRLF→LF) does not bump `updated` or `revision`, while still checking `if-rev:`.
  - Re-applying an existing collection/tag/link or removing an absent tag/link is a no-op.
  - `link <src> -<target>` succeeds as a no-op even if `<target>` does not exist; `+<target>` requires `<target>` to exist. Self-links fail.
  - Deleting a note (`rm`) removes incoming/outgoing edges and bumps `updated` + `revision` (emitting `metadata` changes) for surviving notes that linked to it.
- **Exact stdout contract (one lowercase line per command):**
  - `init` → `initialized` | `already initialized`
  - `init skills` → `installed <path>` | `already installed <path>`
  - `add` → `saved <id>`
  - `edit` → `updated <id>`
  - `move` → `moved <id> <collection>` | `moved <count> <collection>` (`id:-`)
  - `tag` → `tagged <id> <op>` | `tagged <count> <op>` (`id:-`)
  - `link` → `linked <id> <op>`
  - `rm` → `removed <count>`

## Incremental Sync & Concurrency

```sh
nt changes since:0
```

- Streams JSONL `{revision, operation, id}` (`add` | `edit` | `metadata` | `remove`) strictly after `<revision>`.
- Multiple rows can share one revision (batch mutations, or `rm` cleaning up backlinks). Consume every row for a revision before checkpointing it.
- All read commands open SQLite read-only in WAL mode (safe concurrently alongside writers); writers use a 5-second busy timeout.

## Exit Codes

- `0` — Success (including clean early pipe close).
- `1` — Operational/storage/IO error (including committed-but-output-failed).
- `2` — Invalid input, syntax, or validation error (fix arguments; do not retry unchanged).
- `3` — Missing database (`nt init` needed) or note not found.
- `4` — Retryable conflict (`DatabaseBusy`, `ConcurrentEdit`, or `RevisionConflict` from `if-rev:`). Re-read and retry.
