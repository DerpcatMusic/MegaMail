# Support workspace

MegaMail shows a **Support** view when an external collector provides a workspace
file. Without the file, the view and its command are hidden. Demo mode never
reads it.

## Files

Both files are in `$XDG_STATE_HOME/matari-support/`
(default `~/.local/state/matari-support/`).

| File | Written by | Content |
| --- | --- | --- |
| `workspace.json` | Collector | Cases to show. Private: use mode `0600`. |
| `inbox.changed` | MegaMail | Always empty. Only its modification time matters. |

## `workspace.json`

```json
{
  "version": 1,
  "updated_at": "2026-01-01T12:00:00Z",
  "cases": [
    {
      "id": "EX-1",
      "title": "Example",
      "product": "Example product",
      "status": "needs_reply",
      "updated_at": "2026-01-01T12:00:00Z",
      "summary": "",
      "draft": "",
      "sources": ["mail/1/20", "ticket/4"],
      "timeline": [{ "at": "2026-01-01T12:00:00Z", "text": "Reported" }]
    }
  ]
}
```

- `status` is `new`, `needs_reply`, `investigating`, `waiting`,
  `fixed_unshipped`, `ready_to_follow_up`, `regression` or `resolved`.
- All fields are required. The size limit is 8 MB.
- `mail/<account id>/<UID>` opens that message from the account's Inbox. Other
  sources are plain labels.
- Write a temporary file in the same directory, then rename it. MegaMail checks
  for a change every 2 seconds on a background thread.
- If the file is not valid, MegaMail shows an error and keeps the last good cases.

## `inbox.changed`

MegaMail touches this file when the desktop app lists new Inbox mail and
`workspace.json` exists. The MCP server, refreshes without new mail, older pages
and other folders do not touch it. The first listing of an account without a
cache is only a baseline, so a collector also needs its own timer.

With systemd, use `PathChanged=`.

## Safety

The view does not send or change mail. A suggested reply can only be copied, and
a linked email opens without being marked read.
