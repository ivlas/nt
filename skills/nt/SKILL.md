---
name: nt
description: Capture, search, read, organize, link, and incrementally sync CommonMark notes with the local nt CLI.
---

# nt

`nt` is a local, flagless, configless CLI for CommonMark notes backed by SQLite (`$HOME/.nt/nt.sqlite3`).

## Core Rules

- **Require user approval before any mutation** (`init`, `add`, `edit`, `move`, `tag`, `link`, `rm`).
- **Flagless CLI:** Never pass `-h`, `--help`, `-V`, `--version`, or `--flag`. Use `nt help [command]`.
- **Never hang on an editor:** Always supply note bodies via stdin or `-- body...` for `add` and `edit`. Calling either without stdin or `-- body...` fails with empty body (non-TTY) or tries to launch `$VISUAL`/`$EDITOR` (TTY). Never supply both non-empty stdin and `-- body...` (exit `2`).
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
nt list 'collection:work/*' tag:rust not:tag:archived limit:50
nt find tag:rust -- 'sqlite wal'
```

When stdout is piped/redirected:
- `list tags` / `list collections` emit one JSON string per line.
- `list ids [filter...]` emits one **bare** canonical UUIDv7 per line (no quotes) — pipes directly into `id:-` with zero `jq`:
  ```sh
  nt list ids 'collection:work/*' tag:rust | nt read id:-
  ```
- `list` / `find` stream headerless **JSON-encoded TSV** (one physical line per note):
  ```text
  "<id>"\t"<updated>"\t"<collection>"\t"<title>"\t["tag1","tag2"]\t<outgoing_count>
  ```
  Decode TSV IDs before piping from `find` into `id:-` (`cut -f1` leaves quotes around the UUID; `tr -d '"'` is safe because UUIDv7s contain only `[0-9a-f-]`):
  ```sh
  nt find tag:rust -- sqlite | cut -f1 | tr -d '"' | nt read id:-
  ```

Redirected `list`, `find`, `read`, and `changes` stream rows and exit `0` cleanly on early pipe close (e.g. `| head -n 20`), though SQL-backed `limit:<n>` is preferred.

## Reading & Batching

- **One exact body (raw CommonMark, no wrapper, no added trailing newline):**
  ```sh
  nt show <id>
  ```
- **Complete filtered notes (JSONL when redirected):**
  ```sh
  nt read 'collection:work/*' limit:20
  ```
  Fields: `id`, `created`, `updated`, `revision`, `collection`, `title`, `tags`, `links`, `body`.
- **Arbitrary-ID OR-batching:** Repeating full 36-char `id:<uuid>` in `nt read` combines them with **OR** (and still ANDs other filters like `tag:` or `collection:`). Duplicates collapse, missing IDs are silently omitted, and order stays `updated DESC, id DESC`:
  ```sh
  nt read id:<id1> id:<id2> id:<id3>
  ```
  (Shorter `id:<prefix>` values remain normal AND filters.)
- **Large read batches via `id:-`:** One full UUID per stdin line avoids OS argv limits and composes with other filters (`nt read id:- tag:rust limit:50`). Empty stdin contributes no IDs (returns 0 lines and exits `0` unless explicit full `id:<uuid>` args are also given).

## Query Filters & Lexical Rules

Supported filters in `list`, `list ids`, `read`, and `find` (combined with AND):

| Filter | Meaning |
| --- | --- |
| `id:<prefix>` | Index-backed UUIDv7 prefix match (include hyphens where reached) |
| `collection:<path>` | Exact collection match |
| `collection:<path>/*` | Subtree match (`<path>` and any descendant `<path>/...`; quote in shells to avoid globbing) |
| `tag:<tag>` | Has tag |
| `links-to:<target-id>` | Backlinks: notes pointing to `<target-id>` (full 36-char ID) |
| `linked-from:<source-id>` | Outgoing targets: notes pointed to by `<source-id>` (full 36-char ID) |
| `created-since:<ts>` | `created >= <ts>` (inclusive) |
| `updated-since:<ts>` | `updated >= <ts>` (inclusive) |
| `not:<filter>` | Negates one structured filter (not `limit:` or search terms) |
| `limit:<n>` | Explicit positive integer bound (non-repeatable) |

- **Half-open date ranges `[start, end)` using `not:`:**
  ```sh
  nt list created-since:2026-10-01T00:00:00Z not:created-since:2026-11-01T00:00:00Z
  ```
- **`nt find` lexical rules & `--`:**
  - Always put `--` before arbitrary user search text that may contain colons or leading hyphens (e.g. `nt find tag:rust -- https://example.com error:timeout -1`). Without `--`, lowercase-prefix tokens with `:` are parsed as filters and leading `-` tokens are rejected as flags (exit `2`).
  - Searches titles and bodies using literal complete tokens joined by `AND`: requires at least one searchable alphanumeric token (filter-only or punctuation-only queries exit `2`; use `nt list` for filter-only), with no fuzzy search, no relevance ranking, and **no prefix/substring matching** (`owner` does not match `ownership`).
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
  nt tag <id> -draft +reviewed +rust if-rev:<rev>
  nt link <id> +<target-1> -<target-2> if-rev:<rev>
  nt rm <id1> <id2>
  ```
  `tag` and `link` accept multiple `+`/`-` operations atomically in one transaction and one revision (with optional trailing `if-rev:<rev>`), rejecting conflicting `+`/`-` operations on the same tag or target (exit `2`). `rm` is also all-or-nothing (rejecting duplicates or missing IDs without deleting anything).
- **Atomic batch mutations via `id:-`** (`move`, `tag`, `rm` only — not `link`):
  ```sh
  ids=$(nt list ids collection:inbox tag:done)
  [ -n "$ids" ] && printf '%s\n' "$ids" | nt move id:- archive
  [ -n "$ids" ] && printf '%s\n' "$ids" | nt tag id:- -todo +done
  ```
  - Runs in one transaction with one shared revision; skips already-matching notes without touching them (stdout `<count>` reports requested IDs, not changed IDs).
  - Unlike `read id:-` (which allows empty stdin, duplicates, and missing IDs), mutations with `id:-` reject empty stdin, duplicates, missing IDs (rolling back the entire batch), and `if-rev:`. Both reject blank lines and malformed IDs.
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
  - `tag` → `tagged <id> <ops...>` | `tagged <count> <ops...>` (`id:-`)
  - `link` → `linked <id> <ops...>`
  - `rm` → `removed <count>`

## Incremental Sync & Concurrency

```sh
cursor=$(nt changes head)       # O(1) current global revision
nt changes since:"$cursor"      # changes strictly after cursor
```

- Streams JSONL `{revision, operation, id}` (`add` | `edit` | `metadata` | `remove`) strictly after `<revision>`.
- Multiple rows can share one revision (batch mutations, or `rm` cleaning up backlinks). Consume every row for a revision before checkpointing it.
- All read commands open SQLite read-only in WAL mode (safe concurrently alongside writers); writers use a 5-second busy timeout.

## Exit Codes

- `0` — Success (including clean early pipe close and empty `read id:-`).
- `1` — Operational/storage/IO error (including committed-but-output-failed).
- `2` — Invalid input, syntax, or validation error (fix arguments; do not retry unchanged).
- `3` — Missing database (`nt init` needed) or note not found.
- `4` — Retryable conflict (`DatabaseBusy`, `ConcurrentEdit`, or `RevisionConflict` from `if-rev:`). Re-read and retry.
