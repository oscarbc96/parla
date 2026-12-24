# Canvas and list editing

Status: proposed 2026-12-24, waiting for the owner's approval. No slice starts
before that. Covers the design-drift findings D3-01 to D3-05. Checked by reading
the code at `f8000f836`; nothing was built or run for this document.

Canvases and lists are two tracks. They share no code beyond the design system,
so either can stop without holding up the other.

## 1. Where things stand

| Finding | Checked in the code | Result |
|---|---|---|
| D3-01 Canvas is read-only | `components/src/canvas_view.rs`: loads once, renders, "Open in browser" | Confirmed |
| D3-02 No outline or contributors | Same file; `domain::Canvas` has only `id`, `title`, `body`, `web_url` | Confirmed |
| D3-03 No own-window button | `apps/desktop/src/canvas_viewer.rs` already opens a canvas in a window, from files and messages. The Canvas tab has no button for it | Partly: only the button is missing |
| D3-03 Text not in a centred column | `canvas_view.rs` already uses `LAYOUT_CANVAS_MAX_W` (720 px) with `mx_auto` | Not a bug: the `canvas_tab` baseline pane is narrower than 720 px, so there is nothing to centre |
| D3-04 No item panel or editing | `components/src/list_view.rs`: rows have no click, selection or panel | Confirmed |
| D3-05 No chips, Sort button or board | One text filter and sort by column heading | Confirmed |

What the domain types drop today, and the slices need:

- `Block::Heading` has no level, and blocks have no id. An outline needs both.
- `ListCell::Choices` keeps labels only. Chips and boards need the option id,
  the full option list and the option order.
- `ListDoc` has no views, no row metadata (created, updated, by whom) and no
  way to say whether the viewer may edit.
- `caps.canvases` and `caps.lists` mean "can read". Nothing means "can edit".

PAR-254 owns the look of list cells and the list header (avatars, relative and
overdue dates, icon, subtitle, choice colours). This plan reuses that work and
does not repeat it.

## 2. Two providers, two very different write paths

**Parla Server (codename `native`) is ready on the server side.** It has
documents with block operations, revisions and conflict answers, and lists with
columns, rows, saved table and board views, comments and live events (with the
limits noted in section 3). The
client's native provider exposes none of it: `Capabilities` leaves canvases and
lists off (`crates/providers/native/provider/src/map.rs`).

**Slack is partly known.** Reading works. Writing does not have a usable
capture:

- Lists: only `lists.create` and `lists.records.create` are documented as
  exercised, without a request fixture. Changing a cell is unknown.
- Canvas: edits travel as protobuf. In the committed `document_change` fixture
  the payload has the Automerge magic bytes (`85 6f 4a 83`) inside a protobuf
  field, followed by the type byte of a whole-document chunk. So a canvas is
  probably an Automerge document in an envelope. This is **not proven**: the
  redactor rewrote an id inside the base64, so the chunk is damaged and its
  checksum cannot be checked.
- `document_update` in the fixtures shows ids and times but no readable text.
  It may only announce a change, which the client then fetches. The provider
  page calls it the delta. A new capture has to settle this.

So the editor and the edit contract are proven on `FakeProvider` and Parla
Server first. Slack list editing follows a small capture. Slack canvas editing
follows a spike that may fail.

## 3. Endpoints

`Captured` means a redacted fixture exists. `To capture` names the user action,
not an endpoint: the names are unknown and must not be guessed.

Every row was checked against the provider page, the fixtures and the code.
Parla itself calls only `files.info`, `lists.records.list`,
`conversations.info` and the HTML download today.

### Slack, lists

Source: `docs/providers/slack/web-client/lists.md`.

| Need | Endpoint | State | Slice |
|---|---|---|---|
| Schema, options with colours, views | `files.info` | Captured; parsed by `slack_api` | L1, L2, L3 |
| Last editor of the list | `files.info` `last_editor` | Captured; not parsed yet | L1 |
| Rows, with `created_by`, `updated_by`, `date_created`, `updated_timestamp` | `lists.records.list` | Captured; these four are not parsed yet | L1 |
| Add an item | `lists.records.create` (`list_id`, `initial_fields[]`) | Exercised once; no fixture | L4, L6 |
| Change a cell, for each editable column type | To capture | Unknown | L4, L6 |
| Clear a cell | To capture | Unknown | L4, L6 |
| Read and add a comment on an item | To capture | Unknown | L4, L7 |
| Item activity | To capture; may not exist | Unknown | L4, L7 |
| A saved board view and its order | To capture; only `table` and `record` views were seen | Unknown | L4, L8 |
| Frame received when someone else edits | To capture (two sessions). The web client subscribes with `temp_channel_sub`, which Parla does not send | Unknown | L4, L6 |
| Answer when the viewer may not edit | To capture | Unknown | L4, L6 |

### Slack, canvas

Source: `docs/providers/slack/web-client/canvas.md`.

| Need | Endpoint | State | Slice |
|---|---|---|---|
| Find a conversation's canvas | `conversations.info` `properties.tabs[]` | Seen live; fixture is synthetic | in use |
| Body | GET `url_private_download` | `h1` and `p` seen live; fixture is synthetic | C1 |
| `h2`, `h3`, lists, checklists, quotes, tables in that body | Same GET | To capture; the parser assumes their shape | C1 |
| Contributors | `files.info` `editors[]`, `canvas_creator_id` | Captured; not parsed yet | C1 |
| Live document | POST `/canvas/-/fetch-latest` | Both captured answers are empty; request body redacted | C2 |
| Write | `document_change` frame (sent), POST `/canvas/-/edit-document` | Bodies redacted or damaged; which one saves is unknown | C2 |
| Subscribe to a canvas | `temp_channel_sub` frame (sent) | Captured; Parla does not send it | C2 |
| Someone else's edit | `document_update`, `file_change` frames | Captured; `document_update` payload not decoded | C2 |
| Rejected edit, read-only canvas | To capture | Unknown | C2 |

### Parla Server

Source: `docs/providers/native/protocol.md` 9.10, 9.10.1 and 9.40.5, checked
against the routes in `crates/server/http/src/http/{documents,lists}.rs`. Paths
are under `/v1/workspaces/{w}`. The capabilities are `lists`, `documents` and
`document_ops`. The client calls none of these yet.

| Need | Endpoint | Slice |
|---|---|---|
| Find lists | `GET /lists?scope=&conversation=` | L5 |
| Columns, views, `can_edit` | `GET /lists/{id}` | L5 |
| Rows | `GET /lists/{id}/rows`, pages of at most 200 | L5 |
| Someone else's change | Events `list_updated` (no rows, does not say which row changed), `list_removed` | L5 |
| Add an item | `POST /lists/{id}/rows` (no retry id) | L6 |
| Change or clear a cell | `PATCH /lists/{id}/rows/{row}` with the row `revision`; `409` gives only the new revision | L6 |
| Notes | `GET` and `POST /lists/{id}/rows/{row}/comments`; event `list_row_comment` | L7 |
| Order of cards | `GET` and `PUT /lists/{id}/views/{view}/order`, only for a saved board view | L8 |
| Find documents | `GET /documents?scope=&conversation=` | C3 |
| Body, block ids and block revisions | `GET /documents/{id}` (`content`, `block_meta`) | C3 |
| Contributors | `GET /documents/{id}/revisions` (`author`; the last 50 revisions) | C3 |
| Block edits by anyone, own ones included | Event `document_ops` (`revision`, `author`, `ops`) | C3, C5 |
| Create, replace, restore, rename, sharing change | Event `document_updated` (summary, no content) | C3, C5 |
| Access lost | Event `document_removed` | C3 |
| Edit | `POST /documents/{id}/ops` (`op_id`, `ops`) | C4 |

There is no `GET` for a document's blocks or for a single row. Three limits
shape the slices:

- **List changes are coarse.** `list_updated` means "read the rows again", up
  to 25 pages for 5000 rows. L5 joins bursts of events into one reload. An
  event that names the row would be better, but it is a server change
  (decision 6).
- **A row conflict has no current value.** The client reads the rows again to
  show it.
- **An ops batch is all or nothing.** `409` lists the conflicting operations
  (with the current block, except for a deleted one) and applies none. The
  client sends the rest again as a new batch.

## 4. Design

### 4.1 Edit contract

Provider-neutral, in `domain`, with `unsupported()` defaults:

- Two capabilities, `canvas_edit` and `list_edit`, plus `can_edit` on each
  `Canvas` and `ListDoc`. A control shows only when both are true. Nothing is
  shown disabled "for later".
- **Lists:** add a row, and set or clear one cell. A write names the row, the
  column, the new value and the row revision when the provider has one.
- **Canvas:** a batch of block operations (insert, update, delete, move), each
  with the block id and base revision. This is the shape Parla Server already
  takes. A provider with a different model translates inside its own crate.
- Results are `Saved` (with new revisions), `Conflict` (with the current value
  when the provider sends it; otherwise the client reads it again) or an error. An edit is shown at once. On a conflict or an error the
  person's text stays on screen with Retry and Discard; it is never dropped
  silently.
- No offline editing: without a connection the controls are read-only.
- No timers for saving beyond one short debounce after typing stops, and no
  polling. Changes by others arrive as provider events.

### 4.2 Lists

- **Item panel:** 400 px (`detail-panel`), opened by clicking a row or with
  Enter on it. Shows all fields, previous and next in the current filter and
  sort order, and marks the selected row. Escape closes it and returns focus.
- **Chips:** status, assignee and due date, each shown only if the list has a
  column that fits. Chips combine with "and"; options in one chip with "or".
- **Sort button:** opens a menu of columns and direction, and shows the same
  state as the column headings.
- **Table or Board:** the board groups by one choice or person column, in
  option order, with a last group for empty cells. Without such a column there
  is no switch. Cards open the same item panel.
- Filter, sort and layout stay on this device and in memory, as Slack's own
  layout and sort changes sent no request.
- Hot path: grouping and filtering run when data or a filter changes, not in
  `render`. Rows and cards are virtualised up to `MAX_LIST_ROWS` (5000).

### 4.3 Canvas

- **Side column:** "On this canvas" (headings, indented by level, click to
  scroll) and Contributors. 240 px, a new token. Hidden when the pane cannot
  fit it beside a readable text column. No headings, no outline.
- **Own window:** a button in the tab calls the existing viewer.
- **Editor:** one text surface over the block model, not one input per block,
  so selection and undo cross blocks. Toolbar as on the board: bold, italic,
  link, checklist, bullets. Status "Saved, edited by".
- **Blocks the editor does not know** (tables, images, embeds) are shown and
  kept as they are. They can never be changed or lost by an edit near them.

## 5. Slices

Each slice is one ticket and one PR. Every slice also meets the repo's normal
gates: failing test first, `en`, `es` and `ca` text and docs, light and dark
baselines, keyboard and screen-reader access, performance budgets.

### Lists

**L1. Item panel, read only.** Domain keeps option ids, option lists, row
metadata and `can_edit`. *Needs:* PAR-254 merged, to avoid conflicts in the
same cells.
- Clicking a row opens the panel and marks the row; Escape closes it.
- Previous and next follow the visible order and stop at the ends.
- Every column kind renders in the panel, including empty cells.
- No edit control and no notes heading appear.

**L2. Filter chips and Sort button.** *Needs:* L1.
- Chips appear only for columns the list has, and combine as in 4.2.
- Two options with the same label filter separately (matched by id).
- "Due" is tested with a fixed clock, across a time zone change.
- The Sort menu and the headings never disagree.
- Clearing all chips gives back the original rows and order.

**L3. Board view, read only.** *Needs:* L1.
- Groups follow option order; empty cells land in the last group; a row with
  two choices appears once in each group.
- Chips and sort keep working when the layout changes.
- A 5000-row board stays inside the scroll budgets.
- A list with no groupable column shows no switch.

**L4. Capture Slack list writes.** Research only, in a private test workspace,
under the `web-client-recon` rules. *Needs:* a person to approve the writes.
- Every "To capture" row in section 3 has a fixture, or a line saying it was
  tried and what happened.
- `recon:check` is clean, and the provider page is updated.

**L5. Lists from Parla Server, read only.** *Needs:* L1.
- The provider reports `lists` only when the server announces it.
- A list opens with the same view and panel as any other.
- `list_updated` reloads the open list and keeps the selection and the scroll
  position. A burst of events makes one reload, not one each.
- `list_removed` closes the list with a message.

**L6. Edit cells and add an item.** The contract, `FakeProvider` and Parla
Server first; Slack in a second PR. *Needs:* L5; L4 for the Slack part.
- Text, number, checkbox, date, person and choice cells can be edited from the
  panel. Other kinds stay read-only.
- A failed write and a conflict keep what was typed, with Retry and Discard.
- After a lost answer to "Add item", the client reads the rows again and never
  resends by itself, because the server has no retry id for rows.
- With `can_edit` false, no edit control exists.
- Slack ships only the column types L4 captured.

**L7. Notes and activity.** Notes are comments on the item. *Needs:* L6.
- Notes can be read and added where the provider supports them.
- Activity shows only what the provider returns. It is never made up from the
  row's dates. If there is no source, the section does not exist.

**L8. Move cards on the board.** *Needs:* L3, L6.
- Dropping a card changes the group cell through the L6 write; a failure puts
  it back.
- The same move works from the keyboard.
- Order within a group is saved only when the list already has a saved board
  view that groups by the same column. Otherwise only the cell changes.

### Canvas

**C1. Own-window button, outline and contributors.** Blocks gain ids, headings
gain a level. *Needs:* nothing.
- The button opens the canvas viewer window, and a second click focuses it.
- The outline lists headings in order; a click scrolls to the right one, also
  when two headings have the same text.
- Contributors come from provider data; with none, the section is hidden.
- New baselines at a wide pane show the 720 px column centred, and at a narrow
  pane show no side column.
- Real `h2`, `h3`, list and checklist markup is captured, and the parser is
  corrected where the assumption was wrong.

**C2. Spike: can Parla write a Slack canvas safely?** Research only; ends in a
written yes or no. *Needs:* a person to approve the writes, and a redactor that
decodes these payloads instead of editing the base64.
- An undamaged document passes its Automerge checksum, or the format is shown
  to be something else.
- The envelope fields, the saving call, the acknowledgement and the rejection
  are documented.
- In a test canvas, one paragraph is changed while a second session edits
  another; both edits survive in the web client, and so do a table and an
  image.
- Any new dependency passes `cargo deny`, with its size and memory cost noted.

**C3. Canvases from Parla Server, read only.** *Needs:* C1.
- The provider reports `canvases` only when the server announces documents.
- Tab, viewer window, outline and contributors work as for any provider.
- `document_ops` is applied to the open canvas in order. A gap in `revision`,
  or a `document_updated` with a newer one, reads the document again. Both
  keep the scroll position.
- `document_removed` closes the canvas with a message.

**C4. Editor and toolbar.** The contract, `FakeProvider` and Parla Server.
*Needs:* C3.
- The five toolbar actions work by mouse and keyboard, with undo and redo.
- A canvas with a table, an image and an unknown block is unchanged after an
  edit next to them.
- Input methods with composed text (accents, Japanese) work.
- After a `409`, the operations that did not conflict are sent again and saved;
  the conflicting block keeps the typed text and shows the choice.
- Resending a batch after a lost answer uses the same `op_id` and applies once.
- "Saved" appears only after the provider confirms.
- Typing in a long canvas stays inside the input budget.

**C5. Edits by others while editing.** *Needs:* C4.
- A remote `document_ops` on another block appears without moving the caret.
- The echo of the person's own batch changes nothing on screen.
- A `document_updated` while editing reads the document again and keeps unsaved
  text.
- A remote change to the block being edited follows the conflict rule.
- Closing the view or losing the connection with unsaved text warns first.

**C6. Slack canvas editing.** *Needs:* a yes from C2, and C5.
- The two-session check from C2 passes through the app.
- A canvas the person may not edit has no toolbar.
- If C2 says no, this slice is dropped and Slack canvases keep "Open in
  browser".

## 6. Order

1. L1 and C1. They are independent and useful alone.
2. L2 and L3.
3. L4 and C2, research, alongside step 2.
4. L5 and L6, then C3 and C4.
5. L7, L8, C5.
6. C6, only after a yes from C2.

After steps 1 and 2, D3-02, D3-03 and D3-05 are closed and D3-04 has its panel.
D3-04 closes with L7. D3-01 closes for Parla Server with C4, and for Slack only
with C6.

## 7. Risks

- **Damaging a canvas.** A wrong write can hurt a document other people use.
  That is why C2 has to pass before any Slack canvas code.
- **Undocumented endpoints.** They can change without notice. Slack editing
  has its own capability, so it can be switched off while reading keeps
  working.
- **Editor size.** C4 is the largest slice. If the composer's buffer cannot
  hold blocks, C4 is split into the surface and the toolbar.
- **Redaction.** `recon:check` does not look inside base64 payloads. The
  redactor has to handle them before C2 commits a new fixture.

## 8. Not in this plan

Creating or deleting canvases and lists, renaming them, editing columns, saving
views for others, canvas comments, version history, presence cursors, tables
and images in the editor, offline editing, the browser app and the mobile apps.

## 9. Decisions for the owner

1. **Parla Server before Slack for canvas editing?** Recommended: yes. It is
   the only path known to work today.
2. **If C2 says no,** Slack canvases stay read-only. Recommended: accept that
   now, so the spike can honestly fail.
3. **Test writes** for L4 and C2 need a private test workspace and a go-ahead.
4. **Tab order.** The board has Messages, Canvas, Files; the app has Messages,
   Files, Canvas. Recommended: keep the app's order and correct the board.
5. **"Notes" on the item panel** is read here as comments on the item.
   Recommended: yes. Parla Server has them; L4 finds out for Slack.
6. **Should Parla Server say which row changed?** Without it, each change
   reloads the open list. Recommended: ship L5 without it, measure, then decide.
