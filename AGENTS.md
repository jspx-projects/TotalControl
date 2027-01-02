# Agent guidance

Read this file before starting work in this repository.

## Governing principles

Every decision follows three principles in strict priority order:
**correctness (P1) > stability (P2) > performance (P3)**. A lower priority
never overrides a higher one.

- **Correctness.** Every corner case behaves correctly: all rates and
  cross-family transitions, every personality, startup, stop, recovery and
  the diagnostics. Wrong data or a wrong counter is a defect. A muted
  destination is silent. A routed signal arrives exactly. Never trade
  correctness for latency or convenience.
- **Stability.** Robust under real load and over time: no underruns or
  recoveries in normal use, honest diagnostics, clean recovery. A stability
  margin that costs latency is accepted and documented, not hidden.
- **Performance.** Latency, throughput, CPU use. Pursue only after
  correctness and stability are secured.

The higher priority wins in a conflict. Reject a performance change that
risks correctness. Evidence decides: verify a claim by capture or test
before it becomes a design rule. Full rationale: `docs/TOTALCONTROL-ARCHITECTURE.md`.

### State-transition correctness

A transition is correct only if it reaches the same verified state
regardless of the path that led to it. Reason about every transition as a
precondition, an action and a postcondition.

- **Precondition from ground truth.** Confirm the needed condition (for
  example "the graph is running") from an authoritative source first. A
  fixed delay or a stale proxy is not a precondition.
- **Confirm the postcondition.** Verify from ground truth that the intended
  state holds. Retry while it does not. Never assume the action took effect.
- **One transition, every path.** Every path that changes the state runs the
  same transition. Writing only the new value leaves stale state: a defect.
- **Fresh start is the reference.** When a transition misbehaves, compare it
  with the working fresh-start case and find the unmet precondition.

### Fix the pattern, not the point

Enumerate every instance of an error's class before fixing any of them.
Defects usually have siblings that share the pattern but not the symptom.

- **Enumerate exhaustively.** Search every caller, seed, translation and
  derived value, not only the reported symptom. "I found no other" requires
  an exhaustive search.
- **Fix at the shared layer.** Correct the module, transition or law every
  instance passes through, so the class cannot recur at a new call site.
- **Generic functions stay generic.** A law (threshold, conversion, hold and
  fall, response curve) takes values, not a device identity. Apply it to
  every caller. Each backend supplies only its own inputs. A device branch
  inside a generic law is a point fix.
- **State the pattern.** Name the class, list its instances, and say which
  shared layer owns it. State why at the branch if an instance diverges.

## Required reading before changes

Before changing code, tests, tooling or documentation, read the documents
that own the affected behaviour:

- this file;
- `docs/work/AGENTS.md` for the working-notes sharing rule;
- `docs/TOTALCONTROL-ARCHITECTURE.md` for runtime layers and data flow;
- `docs/spec/TOTALCONTROL-STATE-SPEC.md` for persistence, TCS-state, TCS
  settings and GUI config;
- `docs/spec/TOTALCONTROL-MIXER-STATE-SPEC.md` for the mixer state model,
  field registry and write plan;
- `docs/spec/TOTALCONTROL-GUI-SPEC.md` for visible behaviour;
- the protocol, template, OSC or development-note specification that owns
  the area being changed.

Do not infer behaviour from code alone. If the owning document is unclear
or missing, update it in the same change. A change to user-visible
behaviour or a persisted format is incomplete until its specification and
`docs/TOTALCONTROL-Manual.md` counterpart are updated.

## Documentation rules

`docs/spec/` contains authoritative specifications: reference documents for
the current implementation, not work logs.

- Decoding is unfinished until the owning specification carries it. Every
  verified field, key, encoding, frame rule or behaviour enters `docs/spec/`
  in the same change, and the owning open-items table is updated.
- State **what something is** and how it behaves, positively. No history:
  no retractions, changelogs, capture diaries or "oracle said" narration.
- No personal identifying information in the repository, pull requests,
  commit messages or issues: no serial numbers, USB IDs, hostnames,
  usernames, home-directory paths or device addresses. Use placeholders
  such as `<checkout>`.
- Do not commit captured device state, scenes or a user's current setup.
  Keep captures outside the repository; use synthetic fixtures in tests.
- Keep specifications minimal: tables and short normative paragraphs.
- Open questions, TODOs, capture requests and working notes go in
  `docs/work/`, never in a specification. Notes are local by default; the
  sharing rule is in `docs/work/AGENTS.md`. Committed documents must not
  reference local-only notes.
- `docs/work/TODO.md` is the single prioritised open-work list. Individual
  notes keep their evidence and an open/closed status; closed notes move
  to `docs/work/closed/`. Update note and TODO together when resolved.
- When evidence is incomplete, state the implemented mapping positively
  and keep the open question in `docs/work/`.
- Base UI figures on current TotalMix FX screenshots; the vendor manual
  can lag the shipping application.
- `docs/TOTALCONTROL-Manual.md` is the end-user documentation. User-facing
  behaviour in a specification needs a manual counterpart. How-to material
  belongs in the manual, not in a specification.

## Specification writing rules

The test: a proficient designer who has never seen the code can rebuild
the protocol or behaviour from the section alone.

- Define every term once, at the top of the section, in a terms table
  (term, address/shape, one-sentence definition). Use only that term
  afterwards. Synonyms are defects.
- Plain English; technical language only through defined terms. No framing
  language ("in designer's words", "as the vendor would say").
- Positive statements only. Define a thing by what it is and does; drop
  negated framing such as "transport driver, not a mixer". Exception: an
  open item may state an exclusion that narrows future investigation.
- Byte/word layout tables are mandatory: address ranges, sizes, counts,
  laws. State how much of each structure is decoded and what is unknown.
- Normative text carries only verified behaviour. Everything unsettled
  goes into a named "Open items" subsection. State the exact device state
  a claim was verified in.
- Distinguish verified from assumed at every step. State verified
  conclusions with their capture or test. Label the rest hypothesis and
  name the deciding evidence. Create no new structural concept without
  capture evidence and a user-approved name. Confirm naming impact with
  the user before code changes when evidence contradicts a prior claim.
- A conclusion requires **complete** evidence. Enumerate every contributor
  — every write, term and dispatch case — rather than stopping at the
  first hit. State the scope checked. Keep anything unexamined open. A
  confident wrong conclusion is worse than an open question.
- Retire a renamed concept's old name everywhere in the same change:
  specification, code, comments, work notes, tests, manual. Renames go
  through the user first.
- One idea per sentence, in specifications and in replies to the user.

Authoritative files:

- `docs/TOTALCONTROL-ARCHITECTURE.md` — runtime layers, device service,
  data flow, state ownership, host latency model.
- `docs/spec/DRIVER-DESIGN.md` — kernel transport contract, URB engines,
  hwdep ABI, quirks, recovery, driver extension.
- `docs/spec/TOTALCONTROL-GUI-SPEC.md` — visible UI, panels, gestures.
- `docs/spec/TOTALCONTROL-SERVER-SPEC.md` — lifecycle, unit ownership,
  serving states, startup mismatch, candidate selection, advertising.
- `docs/spec/TOTALCONTROL-CLIENT-SPEC.md` — TCS↔GUI link protocol, undo
  journal, settings and dialog planes, client rights, submix scope.
- `docs/spec/TOTALCONTROL-STATE-SPEC.md` — TCS-state and settings
  ownership, autosave, restore, layout files.
- `docs/spec/TOTALCONTROL-MIXER-STATE-SPEC.md` — mixer state model, field
  registry, device profile, actions, write plans, failure matrix.
- `docs/spec/TOTALCONTROL-SCENE-SPEC.md` — mixer scene and persistence.
- `docs/spec/TOTALCONTROL-DEVICE-PROFILE-SPEC.md` — profile table,
  selection, TCS operations, capabilities, scene compatibility.
- `docs/spec/TOTALCONTROL-OSC-SPEC.md` — OSC 1.96 and Global OSC transport.
- `docs/spec/TOTALCONTROL-MIDI-SPEC.md` — USB-MIDI transport, limits,
  Mackie Control surface support.
- `docs/spec/FIREFFACE-UCX-PROTOCOL-SPEC.md` — UCX transport, registers,
  controls, metering.
- `docs/spec/FIREFFACE-UC-PROTOCOL-SPEC.md` — UC protocol and controls.
- `docs/spec/BABYFACE-CLASSIC-PROTOCOL-SPEC.md` — classic transport,
  channel model, mixer writes, preamps, metering, hwdep ABI.
- `docs/spec/FIREFFACE-UFX-PROTOCOL-SPEC.md` — UFX differences from UCX.
- `docs/spec/BABYFACE-PRO-PROTOCOL-SPEC.md` — Babyface Pro differences
  from the classic specification.
- `docs/spec/FIREFFACE-UFX-II-PROTOCOL-SPEC.md` — UFX II (CUFXP)
  descriptors, flush law, metering.
- `docs/spec/FIREFFACE-UFX-III-PROTOCOL-SPEC.md` — UFX III differences
  from UFX II.
- `docs/spec/FIREFFACE-UCX-II-PROTOCOL-SPEC.md` — UCX II (USBH19)
  descriptors, flush law, metering.
- `docs/spec/BABYFACE-PRO-FX-PROTOCOL-SPEC.md` — Babyface Pro FX (USBH19)
  differences from the classic specification.
- `docs/spec/DIGIFACE-USB-PROTOCOL-SPEC.md` — Digiface USB (CHM)
  descriptors, queued cell setter, transport facts.
- `docs/spec/FIREFFACE-802-PROTOCOL-SPEC.md` — Fireface 802 differences
  from the UFX specification.
- `docs/spec/FIREFFACE-UFX-PLUS-PROTOCOL-SPEC.md` — UFX+ differences
  from UFX III.
- `docs/spec/MADIFACE-PRO-PROTOCOL-SPEC.md` — MADIface Pro differences
  from Babyface Pro.
- `docs/spec/MADIFACE-USB-PROTOCOL-SPEC.md` — MADIface USB differences
  from Digiface USB.
- `docs/spec/FIREFFACE-UC-II-PROTOCOL-SPEC.md` — UC II (USBH19
  shared-tail) descriptors, flush law, metering.
- `docs/spec/DIGIFACE-AES-PROTOCOL-SPEC.md` — Digiface AES (USBH19
  dedicated input head) descriptors, flush law, metering.
- `docs/spec/MULTIFACE-III-PROTOCOL-SPEC.md` — Multiface III (USBH19
  shared-tail) descriptors, flush law, metering.
- `docs/spec/MULTIFACE-DANTE-PROTOCOL-SPEC.md` — Multiface Dante (USBH19
  shared-tail) descriptors, flush law, metering.
- `docs/spec/DIGIFACE-DANTE-PROTOCOL-SPEC.md` — Digiface Dante (CDF)
  patcher, flush law, open items.
- `docs/spec/DIGIFACE-RAVENNA-PROTOCOL-SPEC.md` — Digiface Ravenna (CDF)
  patcher, flush law, open items.
- `docs/spec/MADIFACE-XT-PROTOCOL-SPEC.md` — MADIface XT differences
  from Digiface USB.
- `docs/spec/DIGIFACE-AVB-PROTOCOL-SPEC.md` — Digiface AVB (CDF)
  patcher, flush law, open items.
- `docs/spec/RME-USB-IO-PROTOCOL-SPEC.md` — RME USB.IO (CDF)
  patcher, flush law, open items.
- `docs/spec/FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md` — Windows USB
  Settings applet and driver settings law for all internal types.
- `docs/spec/USB-MADI-PROTOCOL-SPEC.md` — USB.MADI (CHM)
  topology, clocks, open items.
- `docs/DEVELOPMENT-TOOLS.md` — development-only backends and tools.

## UI rules

All UI layout and interaction rules live in `docs/spec/TOTALCONTROL-GUI-SPEC.md`.
Do not duplicate them here. When a rule is missing, add it to the spec.

- Read the owning specifications for GUI changes: GUI-SPEC for layout and
  visible state, and the state or device specification that owns the data.
  The spec is authoritative. Resolve any implementation/spec disagreement
  in the same change.
- The GUI carries labels, values and controls. Explanations belong in the
  manual. No permanent explanatory paragraphs in dialogs, panels or cards.
- A short tooltip of a few words is allowed when an effect is not obvious.
  Longer guidance and host configuration go in the manual.

Required before changing any channel or settings layout:

- A hidden control keeps its grid row as a nonvisible filler.
- A settings card always contains all nine rows, even when empty.
- A channel template keeps every reserved row when an element is omitted.
- Read `docs/spec/TOTALCONTROL-CHANNEL-TEMPLATE-SPEC.md` ("An omitted
  element leaves its row empty, and the rows below keep their position")
  and GUI-SPEC §4 before editing a card.
- Test the card with every optional control hidden, not only fully populated.

## Git workflow

`main` is protected. Every change lands through a pull request. Never
commit or push directly to `main`.

- Start from current `main` (`git switch main && git pull --ff-only`),
  then create a short-lived branch. Prefixes: `fix/`, `feat/`, `perf/`,
  `docs/`, `test/`, `chore/`. One branch and one PR per logical change.
- Keep commits atomic. Explain why in the commit message and PR
  description, using `.github/pull_request_template.md`.
- Push only when ready for review or when the user asks.
- **Ask the user before creating a pull request, every time.** A draft
  counts. Work stays local until the user asks for a PR.
- Wait for CI after opening a PR. Never merge with a failing or missing
  required check, or without the user's explicit approval.
- Squash-merge by default: `main` stays linear, one revert point per PR.
  Rebase-and-merge only for a deliberately clean series. No merge commits.
- After merging: delete the branch, fast-forward local `main`, run
  `git fetch --prune`. Rebase feature branches on `origin/main` when
  needed (`--force-with-lease`). Never force-push `main`.
- Do not mix unrelated driver, UI, documentation and tooling changes in
  one PR unless required for the same tested behaviour.
- Hardware and driver PRs record model, transport, firmware, quantum,
  test evidence, and confirmation that the user scene and
  `~/.config/totalcontrol/gui.json` were preserved.

### Pull request descriptions

- List every addressed item as a complete checklist, in plain language.
  No internal phase labels such as "Phase A".
- Name the outcome, not the investigation method. Do not mention vendor
  binary analysis in the title, body or commit messages. For example:
  "update device profiles".
- State the audio impact of driver and audio changes honestly. If no
  audible problem is fixed, say so explicitly.
- Positive, verified statements only. No development history.

## Shared behaviour and device delegation

Shared code owns the shared model, validation, transitions, restoration,
persistence, GUI and OSC mapping. Device code supplies only what differs:
addresses, writes, mechanisms, returns, unsupported controls.

- Keep a shared action in one flow. Delegate the device write narrowly.
- Branch per device only when the model lacks the control or implements
  a different model. Keep the branch small and state the limitation there.
- Check every shared change against every mapped model. Change the shared
  flow for common behaviour. Test shared semantics and device writes
  separately.
- Apply the same split to all shared mixer features.

## Windows VM and TotalMix

- Before Windows VM, TotalMix FX or OSC/USB-capture work, read the
  desk-local note `~/Documents/totalmixremote/WOW.md`. It carries VM SSH
  access, OSC ports, shared folders and discovery scripts. If absent,
  ask the user. Its concrete values are never committed.
- The VM blocks ICMP. Judge reachability by SSH, not by ping.

## Working rules

- Windows/oracle coordination uses the NAS mailbox. Linux owns
  `LINUX-STATUS.md`, `LINUX-REQUESTS.md`, `DECISIONS.md`, `analysis/*`
  and `coordination/inbox/windows/*`.
- Push only to `jspx-projects/TotalControl`. Open or update PRs only
  there, and never comment on another repository's PR without explicit
  permission for that action.
- Contributor communication needs the user's approval first. Draft the
  message for approval. Do not send unprompted.
- Do not use the question tool. Ask questions as plain text in the reply.
- The UI is part of this repository. No external development remote; the
  imported upstream history is on `archive/tuxmix-upstream`.
- Preserve the user scene and `~/.config/totalcontrol/gui.json`. Leave
  the device on the user's scene after hardware tests. One Fireface.
- Prefer lab helpers in `/usr/local/sbin` (`reset-fireface-usb`,
  `reload-fireface-uc`, `ff-lab`) over raw `sudo rmmod`/`insmod`. See
  `docs/DEVELOPMENT-TOOLS.md` ("Lab helpers") and `scripts/lab/`.
- Bench material lives in `docs/work/bench/`, never `/tmp`. Scripts
  locate themselves relatively. Reusable tools graduate to `tools/` or
  `scripts/` through a PR. Worktrees live in `<checkout>-wt/`.
- Bench scratch filing rules live in `docs/work/AGENTS.md`.
- Verify with `cargo test -p totalcontrol-core --lib --features alsa`
  and `cargo test -p totalcontrol-gui`.
- Do not run `cargo fmt` or `rustfmt`. Keep edits in surrounding style.
- Update any resolved open work item in the same branch and PR. An
  unchanged item invites duplicate work.
- Never replace device-backed behaviour with host approximations. Unknown
  registers go to `docs/work/` as capture requests.
