# Working notes

This directory holds open questions, TODO lists, capture requests,
investigations and handovers. It is not part of the specification; the
authoritative model lives in `docs/spec/`.

## Sharing rule

- Work notes are local by default. A local `.git/info/exclude` keeps new
  files in this directory out of commits.
- A note is shared only by an explicit decision: `git add -f
  docs/work/<note>.md`. The explicit add is the sharing decision.
- Share a note when other contributors need it to continue the work: a
  component backlog, an open-item list, a capture request the
  specifications rely on, or the investigation behind a specification
  decision.
- Personal notes, scratch and drafts stay local.
- `git ls-files docs/work/` shows the shared notes.
- Committed documents must not reference local-only notes. Anything a
  specification relies on belongs in the specification itself or in a
  shared note.

## Content rules

- The root `AGENTS.md` rules apply here too: no personal identifying
  information, no serial numbers, USB vendor/product IDs, hostnames,
  usernames or home-directory paths; no captured device state.
- Distinguish verified from assumed at every step. Name the capture or
  test behind a verified claim; label the rest as hypothesis and say
  what evidence would decide it.
- Backlog items carry a status: open, needs-capture, optional, done.
- One idea per sentence.
- Never refer to decoding or reverse-engineering the RME binaries in
  commit messages, pull request titles or descriptions, or issues.
  Most particularly not in pull request names. Name the outcome
  instead, for example: "update device profiles" or
  "finalize device profiles".

## Scratch decode filing

- Save every binary decode as decompiled C in a `.c` file.
  Batch each Ghidra decompilation to named `.c` files in the scratch
  directory.
  Keep the matching `.log` beside each `.c` file.
  A decode that exists only in a report or a chat message is not
  saved.

## Specification content rule (local note, 2026-12-26)

- Specifications in `docs/spec/` state the device protocol and how
  TotalControl deals with it. They state it positively, as law.
- Specifications carry no references to the vendor's code and no
  description of its internal structure: no vendor class or function
  names, no settings-class names from the vendor binary, no vtable
  slots, no code addresses, no dispatcher, patcher or setter
  narration, and no sentences that attribute a behaviour to the
  vendor application or its host. A sentence of the form "the vendor
  host receives the dump in its dispatcher" does not belong in a
  specification. The protocol statement is: words arrive with these
  addresses, this format and this completion evidence.
- A fact decoded from the vendor binary enters a specification as a
  protocol statement (a register, a word, a table, a law), with its
  verification status stated in device terms: measured on a unit, or
  not yet measured.
- Narration of how the vendor application does something belongs next
  to the decode that produced it, in the annotated `.c` decode files
  in the bench decode directory. It does not belong in a specification.
- TotalControl terms are the specification terms. The mapping from a
  TotalControl term to a vendor code name, where a decode needs it,
  lives next to the decode, not in the specification.