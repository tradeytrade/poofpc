# Security

## What to expect

PoofPC is **not** a sandbox, and it does not isolate programs. It never runs files from a session, but it does not
protect you from them either. Closing it is normal deletion, not secure erasure.

These would be security problems, and reports are welcome:

- PoofPC deletes, changes or reads something outside its own session.
- PoofPC deletes a session that another running copy is using.
- A cloned repository, or a file in a session, makes PoofPC or Git run a program.
- The Git allowlist can be bypassed.

## Reporting

Please [report it privately](https://github.com/tradeytrade/poofpc/security/advisories/new) instead of opening a
public issue. Only the latest release is supported.
