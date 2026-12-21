# Agent guidance

Read this file before starting work in this repository.

## Governing principles

Every decision follows three principles in strict priority order:
**correctness (P1) > stability (P2) > performance (P3)**. A lower priority
never overrides a higher one.

- **Correctness.** Every corner case behaves correctly: all rates and
  cross-family transitions, every personality, startup, stop, recovery and
  the diagnostics. Wrong output data or a wrong counter is a defect
  regardless of load. A muted destination is silent; a routed signal
  arrives exactly; a counter means what it says. Never trade correctness
  for latency or convenience.
- **Stability.** Robust under real load and over time: no underruns or
  recoveries in normal use, honest diagnostics, clean recovery. A stability
  margin that costs latency is accepted and documented, not hidden.
- **Performance.** Latency, throughput, CPU use. Pursue only after
  correctness and stability are secured.

When goals conflict, the higher priority wins. Reject a performance change
that risks correctness. Minimise latency within the correctness and
stability constraints. Evidence decides: verify a claim by capture or test
before it becomes a design rule. The full rationale and examples are in
`docs/TOTALCONTROL-ARCHITECTURE.md` ("Governing principles").

### State-transition correctness

Correctness is establishing the same preconditions every time. A transition
is correct only if it reaches the same verified state regardless of the path
that led to it — a fresh start, a mode switch, an idle change, a recovery.
Reason about every transition as a precondition, an action and a
postcondition.

- **Establish the precondition from ground truth.** Confirm the condition the
  action needs (for example "the graph is running") from an authoritative
  source before acting. A fixed delay, or a proxy that can read stale or
  empty, is not a precondition. If the precondition cannot be confirmed, the
  action is not yet safe to run.
- **Confirm the postcondition.** After the action, verify from ground truth
  that the intended state actually holds. Retry while it does not, and report
  honestly if it cannot be reached. Never assume the action took effect.
- **One transition, every path.** Every code path that changes the state goes
  through the same transition that establishes the precondition and confirms
  the postcondition. A path that only writes the new value without running the
  transition leaves stale state — a defect, even when the common path works.
- **The fresh start is the reference.** When a transition misbehaves, compare
  it with the fresh-start case that works and find the precondition the
  transition fails to re-establish.

### Fix the pattern, not the point

When an error is found, enumerate every instance of its class before fixing
any of them. An error is rarely alone: a missing delegate, a seed taken
before ground truth arrived, an index translation done by hand — each such
defect usually has siblings in neighbouring paths that share the pattern
but not the symptom.

- **Enumerate the class exhaustively.** Search for every instance of the
  pattern (every caller, every seed, every translation, every derived
  value), not only the reported symptom. "I found no other" is not "there
  is no other" until the search is exhaustive.
- **Fix at the shared layer.** The correction belongs in the one place
  every instance goes through — the module, transition or law that owns
  the pattern — so the class cannot recur at a new call site. A point fix
  at one call site while siblings keep the old pattern is incomplete,
  even when the reported symptom disappears.
- **Generic functions stay generic.** A function that implements a law —
  a threshold, a conversion, a hold and fall, a response curve — takes
  values, not a device identity. Do not gate it on a device, a model or
  a backend. Apply the law unconditionally to every caller. Let each
  backend supply only its own inputs through the parameters: its feed,
  its parameter values, its measured constants. A device branch inside
  a generic law is a point fix. The next device inherits the wrong
  behaviour by default.
- **State the pattern in the report.** Name the class, list its instances
  found, and say which shared layer now owns it. If an instance must stay
  divergent, state why at the branch.

## Required reading before changes

Before changing code, tests, tooling or documentation, read the documents
that own the affected behaviour. The minimum set is:

- this file;
- `docs/TOTALCONTROL-ARCHITECTURE.md` for runtime layers and data flow;
- `docs/spec/TOTALCONTROL-STATE-SPEC.md` for persistence, TCS-state, TCS
  settings and GUI config;
- `docs/spec/TOTALCONTROL-MIXER-STATE-SPEC.md` for the mixer state model, the
  field registry and the write plan;
- `docs/spec/TOTALCONTROL-GUI-SPEC.md` for visible behaviour;
- the device protocol specification, template specification, OSC
  specification or development note that owns the area being changed.

Do not infer the intended behaviour from the code alone. If the owning
document is unclear or missing, update it in the same change. A change that
alters user-visible behaviour or a persisted format is incomplete until its
specification and `docs/TOTALCONTROL-Manual.md` counterpart are updated.

## Documentation rules

`docs/spec/` contains authoritative specifications. Write them as reference
documents for the current implementation, not as a work log.

- Decoding is not finished until the owning specification carries it. Every
  verified field, key, encoding, frame rule or protocol behaviour goes into
  `docs/spec/` in the same change, and the owning open-items table is updated
  with it: a solved row leaves the table, a new question enters it.
- State **what something is** and how it behaves. Do not describe what it is
  not, what it used to be, or what went wrong before.
- No history in specifications: no historical notes, retractions,
  changelogs, capture diaries, or "oracle said" narration. State the model
  positively.
- No personal identifying information anywhere in the repository, pull
  requests, commit messages or issues. Do not put serial numbers, USB
  vendor/product IDs, hostnames, usernames, file paths with a home directory,
  or device addresses there. Use placeholders such as `<checkout>` instead of
  a contributor's local path.
- Do not commit captured device state: raw state dumps, mixer scenes, capture
  files or the values of a user's current setup. Keep captures outside the
  repository and use synthetic fixtures for tests.
- Keep specifications minimal. Tables and short normative paragraphs are
  preferred over prose.
- Put open questions, TODO lists, capture requests and working notes in
  `docs/work/`. They are not part of the specification. Work notes are
  local by default; only explicitly shared notes are committed. The
  sharing rule lives in `docs/work/AGENTS.md`. Committed documents must
  not reference local-only notes.
- The consolidated, prioritized open-work list is `docs/work/TODO.md`,
  grounded in the governing principles; it is the single source of truth
  for what to work on next. Individual work notes keep their evidence and
  carry an open/closed status; closed notes move to `docs/work/closed/`.
  When an item is resolved, update its status and the TODO together.
- The specification describes the shipped model and its device writes. When
  evidence is incomplete, state the implemented mapping positively and keep
  the open question in `docs/work/`.
- Base UI figures on current TotalMix FX screenshots; the vendor manual can
  lag the shipping application.
- The end-user documentation is `docs/TOTALCONTROL-Manual.md`. The specifications
  are for developers; user-facing behaviour described in them must have a
  counterpart in the manual, and how-to material belongs in the manual, not
  in a specification.

## Specification writing rules

How any protocol or behaviour specification is written. The test: a
proficient designer who has never seen the code must be able to rebuild
the protocol or behaviour from the section alone.

- Define every term once, at the top of the section, in a terms table:
  term, address/shape, one-sentence definition. Use that term, and no other
  word, for that concept everywhere afterwards. Synonyms are defects: never
  two names for one thing, and never one name for two things.
- Write in plain English; use technical language only through the defined
  terms. Write the content directly; do not dress it in framing language
  ("in designer's words", "as the vendor would say") that is not part of
  the model.
- Write authoritative, positive statements. Define a thing by what it is
  and what it does. Remove negated framing such as "transport driver, not
  a mixer"; state "transport driver" and let the boundary table carry the
  ownership. Exception: an open item or TODO may state what is excluded
  when that narrows the possibilities for future investigation.
- Keep byte/word layout tables: address ranges, sizes, counts and laws
  within the section. A layout described in prose instead of a table is a
  defect. State how much of each page/structure is decoded and what
  remains unknown.
- Normative text carries only verified behaviour. Everything that evidence
  does not yet settle goes into an explicit "Open items" subsection at the
  end of the section, listed and named (condition, observation, or
  missing mapping) rather than being hinted at inside prose. Where a claim
  depends on a device state, say precisely which state it was verified in.
- An investigation must distinguish verified from assumed at every step.
  State verified conclusions with their capture or test; label everything
  else as hypothesis and say what evidence would decide it. No conclusion
  before its evidence, and do not create a new structural concept (page
  kind, field, block) without capture evidence and a user-approved name;
  if evidence extends or contradicts an earlier claim, first establish the
  naming impact and get that confirmed before code changes.
- A conclusion requires **complete** evidence, not merely present evidence.
  A partial decode, a single sample, or the first matching term is not the
  whole picture. Before stating a value, formula, or behaviour as final,
  enumerate every contributor — every write to a field, every term in a
  computation, every case in a dispatch — and search exhaustively rather
  than stopping at the first hit. "I found no other" is not "there is no
  other" until the search is exhaustive. State the scope of what was
  checked alongside the conclusion and keep anything unexamined explicitly
  open. A confident wrong conclusion is worse than an open question;
  re-derive from the full evidence before reversing or asserting a claim.
- When a concept is renamed, retire the old name everywhere in the same
  change: specification, code and comments, work notes, tests and the
  manual. Renames go through the user before the code lands.
- One idea per sentence. Split compound statements into short sentences.
  Never fuse qualifications, hypotheses or caveats into a single sentence;
  each sentence expresses exactly one fact, claim or question. This applies
  to specification text and to replies to the user alike.

Authoritative files:

- `docs/TOTALCONTROL-ARCHITECTURE.md` — runtime layers, device service, data
  flow, state ownership and host latency model.
- `docs/spec/DRIVER-DESIGN.md` — kernel transport contract, URB engines,
  hwdep ABI, quirks, recovery and driver extension.
- `docs/spec/TOTALCONTROL-GUI-SPEC.md` — visible UI, panels, gestures and
  visible state.
- `docs/spec/TOTALCONTROL-SERVER-SPEC.md` — TotalControl lifecycle, unit ownership,
  serving states, startup mismatch, candidate selection, advertising and release.
- `docs/spec/TOTALCONTROL-CLIENT-SPEC.md` — native TCS↔GUI link protocol,
  undo journal, settings and dialog planes, client rights and submix scope.
- `docs/spec/TOTALCONTROL-STATE-SPEC.md` — TCS-state, TCS settings and GUI
  config ownership, autosave, restore and layout files.
- `docs/spec/TOTALCONTROL-MIXER-STATE-SPEC.md` — the device-independent mixer
  state model, field registry, device profile, actions, write plans and
  failure matrix.
- `docs/spec/TOTALCONTROL-SCENE-SPEC.md` — the mixer scene, its default,
  ownership and persistence.
- `docs/spec/TOTALCONTROL-DEVICE-PROFILE-SPEC.md` — profile table, selection,
  TCS operations, capabilities and scene compatibility.
- `docs/spec/TOTALCONTROL-OSC-SPEC.md` — OSC 1.96 and Global OSC transport,
  address spaces, scales, feedback and mapping.
- `docs/spec/TOTALCONTROL-MIDI-SPEC.md` — USB-MIDI transport, rawmidi
  surface, limits and Mackie Control surface support.
- `docs/spec/FIREFFACE-UCX-PROTOCOL-SPEC.md` — UCX transport, registers,
  controls and metering.
- `docs/spec/FIREFFACE-UC-PROTOCOL-SPEC.md` — UC protocol and controls.
- `docs/spec/BABYFACE-CLASSIC-PROTOCOL-SPEC.md` — Babyface-classic transport,
  channel model, mixer writes, preamps, metering and hwdep ABI.
- `docs/spec/FIREFFACE-UFX-PROTOCOL-SPEC.md` — UFX differences from the UCX
  specification.
- `docs/spec/BABYFACE-PRO-PROTOCOL-SPEC.md` — Babyface Pro differences from
  the Babyface-classic specification.
- `docs/spec/FIREFFACE-UFX-II-PROTOCOL-SPEC.md` — UFX II (CUFXP) descriptors,
  flush law and metering geometry.
- `docs/spec/FIREFFACE-UFX-III-PROTOCOL-SPEC.md` — UFX III differences from
  the UFX II specification.
- `docs/spec/FIREFFACE-UCX-II-PROTOCOL-SPEC.md` — UCX II (USBH19) descriptors,
  flush law and metering.
- `docs/spec/BABYFACE-PRO-FX-PROTOCOL-SPEC.md` — Babyface Pro FX (USBH19)
  descriptors, flush law and metering.
- `docs/spec/DIGIFACE-USB-PROTOCOL-SPEC.md` — Digiface USB (CHM) descriptors,
  queued cell setter, transport facts and open items.
- `docs/spec/FIREFFACE-802-PROTOCOL-SPEC.md` — Fireface 802 differences from
  the UFX specification.
- `docs/spec/FIREFFACE-UFX-PLUS-PROTOCOL-SPEC.md` — UFX+ differences from
  the UFX III specification.
- `docs/spec/MADIFACE-PRO-PROTOCOL-SPEC.md` — MADIface Pro differences from
  the Babyface Pro specification.
- `docs/spec/MADIFACE-USB-PROTOCOL-SPEC.md` — MADIface USB differences from
  the Digiface USB specification.
- `docs/spec/FIREFFACE-UC-II-PROTOCOL-SPEC.md` — UC II (USBH19 shared-tail)
  descriptors, flush law and metering.
- `docs/spec/DIGIFACE-AES-PROTOCOL-SPEC.md` — Digiface AES (USBH19 dedicated
  input head) descriptors, flush law and metering.
- `docs/spec/MULTIFACE-III-PROTOCOL-SPEC.md` — Multiface III (USBH19
  shared-tail) descriptors, flush law and metering.
- `docs/spec/MULTIFACE-DANTE-PROTOCOL-SPEC.md` — Multiface Dante (USBH19
  shared-tail) descriptors, flush law and metering.
- `docs/spec/DIGIFACE-DANTE-PROTOCOL-SPEC.md` — Digiface Dante (CDF) patcher,
  flush law and open items.
- `docs/spec/DIGIFACE-RAVENNA-PROTOCOL-SPEC.md` — Digiface Ravenna (CDF)
  patcher, flush law and open items.
- `docs/DEVELOPMENT-TOOLS.md` — development-only backends and tools.

## UI rules

All UI layout and interaction rules live in `docs/spec/TOTALCONTROL-GUI-SPEC.md`.
Do not duplicate them here; when a rule is missing, add it to the spec.

- Read and observe the owning specifications when making GUI changes:
  `docs/spec/TOTALCONTROL-GUI-SPEC.md` for layout, interaction and visible
  state, and the state or device specification that owns the data shown. The
  spec is authoritative; when the implementation and the spec disagree,
  resolve it in the same change.
- The GUI carries labels, values and controls. Explanations belong in the user
  manual. Do not add permanent explanatory paragraphs to dialogs, panels,
  cards or sections.
- A control or section may carry a short tooltip of a few words when its effect
  is not obvious (for example "Better audio performance, increases power
  usage."). Longer guidance, caveats and host configuration go in the manual.

Required before changing any channel or settings layout:

- A control that is not visible keeps its grid row as a nonvisible filler.
- A settings card always contains all nine rows, even when a row is empty.
- A channel template keeps every reserved row when an element is omitted.
- Read `docs/spec/TOTALCONTROL-CHANNEL-TEMPLATE-SPEC.md` ("An omitted
  element leaves its row empty, and the rows below keep their position") and
  `docs/spec/TOTALCONTROL-GUI-SPEC.md` §4 before editing a card.
- Test the affected card with every optional control hidden, not only with
  the fully populated case.

## Git workflow

`main` is the protected integration branch. Every change lands through a pull
request; do not commit or push directly to `main`.

- Start from current `main`: `git switch main && git pull --ff-only`, then
  create a short-lived branch.
- Use one branch and one PR per logical change. Branch prefixes are `fix/`,
  `feat/`, `perf/`, `docs/`, `test/` and `chore/`.
- Keep commits atomic. Explain why the change is needed in the commit message
  and in the PR description, using `.github/pull_request_template.md`.
- Push the branch only when the change is ready for review or the user asks.
- **Ask the user for permission before creating a pull request, every time.**
  A draft counts as a pull request. A question, a discussion, an investigation
  or a note does not become a pull request unless the user asks for one.
- After the pull request exists, wait for CI. Do not merge with a failing or
  missing required check.
- Do not merge or close a pull request until the user has explicitly approved
  the completed change. Keep it open or draft while work continues; merge or
  close only when the user specifically asks for that action.
- Use squash merge by default so `main` stays linear and each PR has one
  revert point. Use rebase-and-merge only for a deliberately clean commit
  series; do not add merge commits.
- After merging, delete the branch, fast-forward local `main`, and run
  `git fetch --prune`.
- Rebase a feature branch on `origin/main` when needed and push it with
  `--force-with-lease`. Never force-push `main`.
- Do not mix unrelated driver, UI, documentation and tooling changes in one
  PR unless they are required for the same tested behaviour.
- Hardware and driver PRs record the device model, transport, firmware,
  quantum, test evidence, and confirmation that the user scene and
  `~/.config/totalcontrol/gui.json` were preserved.

### Pull request descriptions

- List every item the PR addresses as a complete checklist. Use plain
  language; do not use internal phase labels such as "Phase A".
- State the actual problems solved and why they matter. For driver and audio
  changes, state the audio impact: which audible or behavioural problem the
  change fixes.
- Be honest about impact. If no audible or user-visible problem is solved
  (for example a correctness or diagnostics fix), say so explicitly. Do not
  imply an audible fix that was not verified.
- Follow the specification publication rules: positive, verified statements
  backed by capture or test evidence, and no development history.

## Shared behaviour and device delegation

The Control Room is one device-independent feature. Shared code owns the
monitor model, assignments, action validation, state transitions, restoration,
persistence, GUI and OSC mapping. Device code supplies only the operations
that differ: matrix or register addresses, output-level writes, monitor-mute
mechanism, FX returns and unsupported controls.

- Keep a Control Room action in one shared flow. Delegate the device write to
  a narrow method instead of duplicating the action for each model.
- Add a device-specific branch only when the model genuinely lacks the control
  or its protocol implements a different model. Keep that branch small and
  state the limitation at the branch.
- Check every Control Room change against every mapped model. When the
  behaviour is common, change the shared flow; do not leave one model with the
  old rule.
- Test the shared semantics across profiles and the device-specific writes
  separately.
- Apply the same split to other shared mixer features: share orchestration and
  state, delegate protocol differences.

## Windows VM and TotalMix

- Before any Windows VM, TotalMix FX, or OSC/USB-capture work, read the
  desk-local way-of-working note `~/Documents/totalmixremote/WOW.md` first.
  It carries the VM SSH access, TotalMix OSC ports, shared-folder paths and
  discovery scripts so they are not rediscovered every session.
- The note and its concrete desk values (host, account, key) are desk-local
  and are never committed; this pointer is the durable entry point. If the
  note is absent, ask the user instead of guessing access details.
- The VM blocks ICMP: judge reachability by SSH, not by ping.

## Working rules

- Use the NAS coordination mailbox for Windows/oracle questions and
  acknowledgements. Linux owns `LINUX-STATUS.md`, `LINUX-REQUESTS.md`,
  `DECISIONS.md`, `analysis/*` and `coordination/inbox/windows/*`.
- Push only to our own repository, `jspx-projects/TotalControl`.
- Open or update pull requests only in our own repository,
  `jspx-projects/TotalControl`. Never open, update, or comment on a pull
  request in any other repository without explicit permission for that
  specific action each time.
- Communication with other contributors requires the user's approval first.
  This includes PR/issue comments that mention or address a contributor,
  review requests, and messages on any coordination channel. Draft the
  message for the user to approve; do not send it unprompted. A direct
  instruction from the user to contact a specific contributor approves that
  one communication.
- The UI is part of this repository. Do not add an external TotalControl development
  remote; the imported upstream history is on `archive/tuxmix-upstream`.
- Preserve the user scene and `~/.config/totalcontrol/gui.json`. Leave the device on
  the user's scene after hardware tests.
- One Fireface at a time.
- Bench/lab helpers are installed in `/usr/local/sbin` with scoped
  password-free sudo: `reset-fireface-usb` (USB reset without unplugging),
  `reload-fireface-uc` (module reload), `ff-lab` (meter debugfs probes).
  Prefer these over raw `sudo rmmod`/`insmod`; source copies are in
  `scripts/lab/` and the full usage, recovery sequence and sudoers setup
  are in `docs/DEVELOPMENT-TOOLS.md` ("Lab helpers"). `scripts/bench-reload.sh`
  automates a checkout-build swap.
- Investigation tooling, scratch scripts, fetched reference source and
  measurement data live under `docs/work/bench/` (`tools/`, `ref/`,
  `data/`), kept local by the existing `docs/work/` exclude mechanism.
  Never store them in `/tmp` — it is wiped on reboot. Scripts locate
  themselves relative to their own path, not an absolute scratch dir.
  Reusable tools graduate to `tools/` or `scripts/` through a PR. Git
  worktrees live in a persistent sibling directory
  (`<checkout>-wt/`), never under `/tmp`.
- Verify with `cargo test -p totalcontrol-core --lib --features alsa` and
  `cargo test -p totalcontrol-gui`.
- Do not run `cargo fmt` or `rustfmt`, and do not apply formatter-only
  changes. The tree is not formatter-clean, so keep edits in the surrounding
  style and leave unrelated formatting alone.
- When a change resolves or advances a published open work item — a
  `docs/work/` backlog row, a capture request, or an issue — update that item
  in the same branch and pull request: mark it done or remove the request. An
  open item left unchanged invites a second implementation of the same work.
- Do not replace device-backed behaviour with host-side approximations. If the
  unit supports something and the register is unknown, add it to
  `docs/work/` and request a capture.
