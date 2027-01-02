# TotalControl GUI specification

This document defines the visible TotalControl interface for the Fireface UC
and UCX: layout, controls, panels, gestures and motion. Runtime structure,
state ownership and device I/O are in
[`../TOTALCONTROL-ARCHITECTURE.md`](../TOTALCONTROL-ARCHITECTURE.md). The
end-user manual is [`../TOTALCONTROL-Manual.md`](../TOTALCONTROL-Manual.md).

## Contents

1. [Mixer layout](#1-mixer-layout)
2. [Channel strip](#2-channel-strip)
3. [Runtime reference](#3-runtime-reference)
4. [Settings panel](#4-settings-panel)
5. [Equalizer panel](#5-equalizer-panel)
6. [Dynamics panel](#6-dynamics-panel)
7. [FX panel](#7-fx-panel)
8. [Output balance](#8-output-balance)
9. [Pan and balance](#9-pan-and-balance)
10. [Motion](#10-motion)
11. [Stereo link](#11-stereo-link)
12. [Control Room](#12-control-room)
13. [Latency display](#13-latency-display)
14. [State references](#14-state-references)
15. [Control invariants](#15-control-invariants)
16. [TCS tray surface](#16-tcs-tray-surface)
17. [GUI design rules](#17-gui-design-rules)
18. [Restricted client](#18-restricted-client)

## 1. Mixer layout

The Mixer is the default view on startup. TotalControl presents three channel
rows:

1. Hardware Inputs
2. Software Playback
3. Hardware Outputs

Each row is a horizontal row of channel strips. Every section carries an
uppercase header — HARDWARE INPUTS, SOFTWARE PLAYBACK, HARDWARE OUTPUTS,
CONTROL ROOM — and each header spans the width of its own strips, opened by an
accent tick and closed by a matching block; the slack between sections is the
break in the line. Each row scrolls horizontally on its own. A row's header
scrolls with its strips.

The right sidebar contains the device card, Undo/Redo, global mute/solo, the
FX knob, group and snapshot controls, and layout. It stays in the layout as
the window narrows. Its logical width is fixed at 162 px; Ctrl+wheel over the
sidebar zooms it independently of the mixer. It has its own collapse toggle
at the bottom-right corner, below the panels. The column carries no title.
The toggle slides the column between its expanded width and the collapsed
rail width.
The slide runs at the constant-speed width tween the strip panels use.
A toggle pressed mid-slide redirects the slide from the width on screen.
The collapsed rail shows only after a closing slide settles.
The column's left and right borders are equal (`SPACE_MD`); panel content
shares them, with no extra left indent. The Options caption column is a
fixed 40 px, sized to the longest caption (`routing`); the segmented controls
fill the rest of the row.
In TotalControl-client mode the Undo/Redo buttons dim on the server journal's
undo and redo depths: a button is enabled only while its depth is non-zero.
The server journal is the authority.
In direct mode a button is enabled only while its local stack is non-empty.
Both buttons keep a persistent slot-like face, like the snapshot buttons, so
the pair always reads as buttons, and sit a little taller than a bare label.
An enabled button carries the snapshot's selected surface — a little lighter
than the resting button — with a primary-colour label; a disabled button a
step darker, recessed toward the app background, with the shared disabled
label. Press darkens an enabled button.

The window has two regions with separate scales, scrollbars and resizing.
The left window holds the top bar, the mixer rows, the FX slideout and the
Control Room; one scale drives all of it. The right window is the control
strip alone, at its own scale. The left window's vertical scrollbar stands
at its right border, between the two windows, over its full height below the
top bar. Its channel is always reserved: a strip the width of the bar,
painted in the border colour at every window size. The Control Room
right-aligns to that channel, not to the window edge. The vertical thumb
appears only when the mixer content is taller than the viewport. The thumb
rests in the mid-gray blend, brightening only on hover or drag. Thumb
presence and size follow the page scrollable's current viewport and content
bounds on every redraw, including the fit state: a zoom or resize that ends
an overflow removes the thumb on the next frame, and the channel stays. The
mouse wheel over the vertical channel scrolls the mixer page.

Each mixer row carries its own horizontal scrollbar. The row's channel band
sits directly under its strips and runs the row's viewport width. The band is
always present: a strip the height of the bar, painted in the border colour at
every window size. The row's thumb appears only when that row's strips are
wider than that row's viewport. The thumb rests in the mid-gray blend,
brightening only on hover or drag. Thumb presence and size follow that row's
current viewport and content bounds on every redraw; a zoom or resize that
ends a row's overflow removes its thumb on the next frame, and the band stays.
The plain mouse wheel over a row's strips scrolls the page vertically.
Shift+wheel over a row scrolls that row sideways. Dragging a row's thumb
scrolls that row only. The scrollbar width is fixed at 6 px at every UI
scale, for the vertical channel and every row band alike; only the content
scales.

Content that overflows its viewport by one logical pixel or less counts as
fitting: no thumb appears. Layout rounding must not light a full-height
thumb that cannot move. The rule holds for every thumb, in both regions.
The scroll range itself stays exact, so a real overflow scrolls to its end.

Each row's viewport ends where the fixed block beside it begins. The source
rows' viewports end at the control strip edge: they reserve the FX column's
showing width. The outputs row's viewport ends at the Control Room's left edge
and rescales with the Control Room's animated width. In two-row mode the
side-by-side source rows share the sources width in proportion to their
content, and each keeps its own scrollbar. The Control Room has no scrollbar
and no channel band: it always shows in full, and the page background shows
below it.

The FX column and the Control Room stay right-aligned
in the left window at every horizontal scroll position, sliding over
the strips when the window is too narrow for both. Each layer paints its own
width only: the FX column's background covers the FX column, and the Control
Room's background covers the Control Room. Each occludes
the rows behind its own painted area only. With the FX column
hidden, no part of the block occludes the source rows above the
Control Room. Vertically, the FX column and the Control Room
ride the left window's vertical scroll: the FX column stays over the two
source rows and the Control Room stays in the hardware outputs row,
sliding up out of view when the mixer scrolls past them. The
`Quick` view follows the same arrangement with its single input and output
strips. The control strip never scrolls horizontally; it scrolls
vertically, with its scrollbar at its right edge, only while expanded and
only when its content is taller than the window. The window's minimum
width is the Control Room section plus the control strip, so the Control
Room never disappears however far the window shrinks.

The global row is `M`, `S`/`F`, `F`.

The left button is the **Mute master**. It is a binary enable over the
automatic mute set. The selection lives on the channel mute leaves: every
channel mute selection joins the set. The master is engaged from the first
frame. The device holds the effective mute: the selection gated by the
enable. A press suspends the master: every effective mute clears and the
selections stay. A press while suspended engages the master and re-applies
every selection. A member click toggles that channel's selection and
removes it from the set, a linked pair leaving together. While the master
is suspended, a mute click selects the channel without audibly muting it.
The master can also be switched off while the set is empty. The set is
global: it silences the channel on every routing.

The middle button is the **Solo master**, the same machine over the solo
selections of the current submix. It is engaged from the first frame. The
selections survive a suspend; the effective solo is gated by the enable.
While it is suspended, an `S` click toggles the selection only and never
solos the channel. In PFL mode it shows `F` while an input or
playback strip is listening; a press then cancels the active PFL and does not
restore it.

In TC client mode the server owns both enables. A press flips the local
flag and sends the flipped target, the same transition the group-link
toggle uses. The served enable flag reconciles on adoption, so a press
from any client — TM Remote, OSC, another TC GUI — shows the same state
here. The server keeps the selections on the channel leaves across
suspend and engage. The master enable gates only the individual selection
term of the effective value it writes to the device; an engaged mute or
solo group keeps its members effective across the suspend, gated only by
its own group enable.

The right `F` is the **global fader group** master, not the FX panel.
Shift+click a strip adds or removes it; the first member turns `F` on. A plain
click moves the focus and leaves the group untouched. While `F` is on, the
members of each row gang level moves and their caps carry the group colour. A
press turns it off and deletes the group: the members lose the colour and
the membership. Pan never gangs. The group is per family: input
faders gang with input faders, software-playback faders with
playback faders, and hardware-output faders with hardware-output
faders. It never affects the stored fader groups `1`–`4`; an empty
group leaves `F` off.

The three masters are switches in the colour of the channel control they
stand for — mute blue, solo yellow, fader-group colour. They are outline
switches like the Stereo switch, with no fill. They use the normal
sidebar button box and centre their label in both axes; the three share
the options-strip width. The `M` and `S` faces derive from the enable and
the selections. While engaged with a selection present, the outline and
label take that colour lightened a little toward white. While engaged
with an empty set, the outline is dimmed in that hue. While suspended
with selections present, the face is the dim tint with the pause mark,
dimmer than the bright outline. A suspended master with no selection
shows the empty face. `F` is dimmed while no group exists. Mute and solo
are engaged from the first frame.

The pause mark is two short, thick bars at seven tenths of the label
height, vertically centred on the label's centre: before the `M`, after
the `S`. The master buttons and the per-channel M/S buttons draw the
same mark at the same proportion of their letter, from one shared
reference.

The `groups` card has four rows of storage places: `M1`–`M4` for the mute
link, `S1`–`S4` for the solo link and `1`–`4` for the fader link, with `edit`
and `clear` below.  A plain press on a place with no members of that link
kind does nothing: an undefined group never lights, whichever client presses
it.  The server enables a group only while it has members, and the GUI lights
a place only on the served enable flag, so a Remote, OSC or MIDI toggle of an
empty place stays dark too.  `edit` opens a
group-assignment session and every storage
place flashes.  Choosing a place keeps only it flashing, seeds it with the
group's current members, suspends that group until the session commits,
and turns the button into `end edit`; clicks on
strips then add or remove members.  `end edit` stores the membership and
engages the chosen link when it has members; an empty commit leaves the
place off.  Choosing another place stores the current one and
starts the next, and Esc cancels the session.  A mute group holds hardware
inputs and software playbacks, or hardware outputs.  It never holds both.
Clicking a channel of the other domain during mute-group editing replaces
the membership with that channel.  A solo group holds hardware inputs and
software playbacks only.  Clicking a hardware output during solo-group
editing empties the group.  A fader group spans all three rows.  Member
mute and solo buttons carry the host's circled letter for membership:
bright while the channel is audibly effective (an engaged containing
group, or the individual selection with the master engaged), dimmed while
a member is not effective.  The circle hides only when the channel is
plainly lit by its own individual selection with the master engaged.  A
selected channel that is not audibly effective — its individual selection
held off by a suspended master, with no engaged group keeping it on —
shows the pause mark instead of the circle.  An engaged group under a
paused master keeps its member audibly on, so that member shows the
circled letter lit, not the pause mark.  During
an edit session a pending member shows the place number instead, and its
button is lit: the pressed edit button is active, so it lights like any
other pressed button.
Clearing is per place: press `clear`, then click the
place.  Clearing a mute group unmutes its members and returns their buttons
to `M` and `S`.  Clicking a strip's M or S button during editing toggles
membership instead of muting or soloing.  Joining changes membership only.
It does not change the channel's mute or solo state.  Joining is additive:
a channel can belong to two named groups of the mute or solo kind.  A fader
cap already in a stored fader group cannot join another stored fader
group; free-group membership coexists with a stored one.  An invalid click
empties the pending membership; an emptied place is off at end edit.  A channel
that was already in the global mute or solo master set stays in that set as
well as joining the group.  A created place — one with members, engaged
or not — carries a small line at the very bottom of its cell in the group
colour, inset from the rounded corners, so an existing-but-off group reads
differently from an empty place.  A linked place keeps its
steady colour: fader groups red, blue, green and violet, mute steel blue,
solo amber.  A fader-linked group tints the caps of its members with its
colour, lifted slightly toward white on the caps alone; the global
fader group tints them yellow while it is ganged.
Joining writes the membership bit at the strip's active submix
destination cell (at Main for the free group; a stored-group join at
Main writes no record for an input or playback strip). A linked pair
joins and leaves together, whichever half was clicked. The GUI sends
origin writes only. TCS applies every group effect, stored and free,
for level, mute and solo, from the synced membership.

The Control Room closes the Hardware Outputs row, flush with the mixer's right
edge. When the row cannot hold both, the Control Room stays on top and covers
the right-hand output strips and the `HARDWARE OUTPUTS` title; the page does
not widen to push the Control Room out of view. Vertically it rides the left
window's scroll, always in its output row.

The device card reads:

```text
Internal, <sample rate>
```

## 2. Channel strip

A full strip contains:

- channel name and type;
- pan or balance knob, or the `MONO` placeholder when neither side has a
  left/right pair;
- mute and solo; outputs use mute and cue;
- level fader and a meter with a coloured RMS bar, a matching peak line and
  peak hold;
- a right-hand column in fixed order: Trim, settings gear, EQ, Dynamics;
- the channel's active panel, when open.

Every full strip has the same height. A collapsed strip uses that same
height, and its rows line up with the full strip's rows: the mute button
sits on the button row, the second button on the readout row below it,
and the meter starts at the same y with the same height as the full
strip's fader canvas. A Settings, EQ, Dynamics, Trim or Route panel opens beside the strip at
that same height. The standard height is 360 px at scale 1.0.

### 1.1 Options menu

The top bar's labels use the dialog text size plus 2 pt. The top bar's
geometry — padding, the wordmark and the bar height — uses the dialog
scale (dialog text size over its 14 pt default). The top bar never uses
the UI scale: a mixer resize or zoom leaves it unchanged, and a dialog
text size change resizes it.
The top bar carries `OPTIONS` beside the view tabs. It opens a menu with
`Audio Config`, `TotalControl`, `MIDI`, `OSC`, `Remote`, `Channel Layout`,
`ARC`, `Control Room`, `Workspace` and `Reset Mix`.
`Audio Config` opens the settings window's Audio tab (§16.10) and is
disabled without a connected device. `TotalControl`, `MIDI`, `OSC` and
`Remote` open their tabs in the settings window (§16.10).
`Channel Layout` opens the settings window on the Channel Layout tab
(§1.4.2, §16.10).
`ARC` opens the settings window on the ARC
tab (§1.4.1, §16.10). `Control Room` opens the settings window's Control Room tab when the
active backend has a mapped Control Room path; it is currently present for the
UCX and omitted for the UC and Babyface-classic until their monitoring writes
are mapped. `Workspace` is a submenu that flies out beside its item on
hover, the main menu staying visible; hovering another item closes it
again. Its entries are `Open Workspace…`, `Save Workspace`,
`Save Workspace As…`, then the factory layouts `5.1 Direct`,
`5.1 → 4.0` and `5.1 Surround`. `Reset Mix` is likewise a submenu that
flies out beside its item on hover, the main menu staying visible;
hovering another item closes it again. Choosing an entry closes the menu, rewrites
the whole mixer and pushes it in a single scene apply:

| Entry | Effect |
|---|---|
| Straight playback with all to Main Out | playbacks 1:1 to the outputs, each also mixed to Main; nothing else routed |
| Straight playback | playbacks 1:1 to the outputs, nothing else routed |
| Clear all submixes | every input and playback send to zero |
| Clear channel effects | EQ, low cut, dynamics, Auto Level, Reverb, Echo and Width off |
| Set output volumes | outputs 0 dB; Main and Speaker B −10 dB |
| Reset channel names | user names cleared |
| Set all channels mono / stereo | every pair's stereo/mono mode |
| Set inputs mono, outputs stereo | the ADM layout |
| Total reset | straight playback to Main, nothing else routed, effects off and output volumes set |

Menu text uses the one font setting (the dialog text size), never the
GUI scale. This covers every menu: the Options menu (including its
Workspace and Reset Mix submenus), the EQ hamburger menu and its
submenus, the EQ type dropdown, the Assign menu, the device picker's
popup, every picker field's open menu (below), and the startup sync
dialog's text (defined by its parity with the menus). Every
list-alike selector is the one picker widget
(`widgets::dialog::MenuPick`): the settings-dialog listboxes, the
device-panel fields, the slideout reference dropdowns, the Quick
view pickers and the FX type and high-cut picks. A picker's closed
face shows the selected entry at the host surface's own size,
height and alignment; its open menu is the central menu card at the
dialog text size, with the current entry selected. The strip-bottom
submix selector keeps its strip toggle face and opens the same
central card (§8.1). The Options menu and its submenus, the device menu, the
EQ hamburger menu and its submenus, the EQ type dropdown and both
levels of the Assign menu are cards from the one central menu widget
(`widgets::menu`) at that size. The device picker's button shows the
selected label at the top bar's text size and opens the device menu
under it; the menu card's left edge aligns with the picker's left
edge, expanding right. The current target is not listed: the picker
face already shows it, and no item is shown twice. Each card
is only as wide as its widest item's measured text — an expandable
item's `▸` marker measured as part of its label — plus item and card
padding and one small slack, so no label wraps. One item's height is
the dialog line law: 1.3 × the text size plus its vertical padding;
a submenu aligns with its parent item by that height, and a scrolling
submenu's height derives from it. A top-bar menu's left edge aligns
with its button's left edge.

Every menu item shares one face law (`theme::menu_item_button`). A
hovered item lights a step brighter than the shared ghost hover, at
the same brightness for every item. A selected item — an open
submenu's parent, or the current value in a single-level list — takes
a desaturated accent face: light, greyed toward the surface, so the
selection is marked without shouting over the hover. The selected
face shows only while the item is not hovered: a hovered selected
item takes the hover face. Selection is the menu widget's own law:
a host passes the selected item's index to the one card builder
once, and the widget renders that item's face; no host marks items
one by one. A list with no current value — an action list, or a
list that does not offer the current value again because the
control's face already shows it — passes no selection. The preset
menus' `Factory` and `Recall` lists highlight the preset last
applied to that channel: the pick is TCS-state, recorded by the
server when the preset action applies and served on the status
plane, so every client highlights the same item across restarts;
a preset Reset clears it on the server. A submenu sits beside its main card in one row,
aligned with its parent item, through the widget's one composition
(`widgets::menu::with_submenu`); it is never nested inside a stack
whose base layer is the main card, because a stack lays every layer
out within its base layer's size and a submenu offset by the main
card's width would have no room to appear.

A menu opens above everything else and never interacts with the
content beneath it: it is the topmost layer, it is never transparent,
and opening it moves or covers nothing by shifting it — content
underneath stays where it is. The menu widget owns this as one
composition: a press catcher over the host's whole area with the
cards painted above it. A host stacks that layer over its content
and changes no allocation for the menu. Widening a host's
allocation to fit the menu pair is not a placement mode: every
host flips the pair inside its visible bound instead. A child menu's first item stands level
with its parent item, beside the main card. The child shifts only
when its level position would leave the visible area: up by the
least amount that keeps it inside, and it scrolls only when the list
alone is taller than the area that can paint it. A menu's left edge
stands at its button's left edge, expanding right at full width;
only when that would carry it past the window's right edge do the
right edges align and it expands left instead. The strip-bottom
submix selector's anchor is its triangle's right edge (§8.1). Dialog body text uses
the same font setting. Settings use standard controls:
independent switches are checkboxes, mutually exclusive choices are radio
buttons, and buttons are reserved for actions.

A checkbox has one outline rule. An unchecked box draws a 1.5 px outline in
the disabled text colour, the same outline a grayed-out checkbox uses. A
checked box that is active draws the outline in the primary white. A checked
box that is disabled keeps the gray outline. The checkbox fill stays the
surface colour and the dialog background is unchanged. A checked box uses the
accent mark. The box is drawn before its label.

**Display truthfulness.** Displayed information is always correct, or a
transitory state is marked (orange). A state that is known not to be
transitory is never shown as pending: the actual value is displayed and a
notice states the change.

**Label capitalization.** Multi-word labels and values use sentence case:
the first word is capitalized and the remaining words are lower case,
except acronyms and proper names. Examples: `Sample rate`, `Clock source`,
`No lock`, `Word clock in`. Section headings keep their upper-case style.

**Settings behaviour.** Every settings page follows one rule: changes
apply as they are made and the page stays open so the effect can be tried
live. The settings window (§16.10) closes by `Escape`, by the window's close
control or by a second press of a settings door. An in-app settings dialog
closes by its single `Close` action. There is no `OK`, `Cancel` or `Apply`
on a settings page. `Cancel` belongs only to confirmation dialogs (below),
which are a different kind.

**Dropdown menus and listboxes.** The open direction is decided against the
parent window, not against the dialog or panel that contains the field: a menu
opens downward whenever its natural height fits between the field and the
window bottom, whatever the dialog's own bottom is. It opens upward only when
the window bottom lacks the room, and it never extends past the window's top
or bottom edge. Menu backgrounds are always opaque: every row, including the
first row of an upward-opened menu and the hovered or selected row, paints the
menu background; transparency is never permitted in a menu or listbox.

Horizontally, a menu keeps its full width. Its left edge stands at the
field's left edge, so it expands rightward. When its right edge would pass
the window's right edge, the menu's right edge right-aligns with the field's
right edge instead. A menu wider than the window starts at the window's left
edge.

A picker field's menu (§16.11.1) is the central card below the field:
it extends to the window bottom edge and scrolls inside itself past
that edge. Wheel over a closed picker field steps its selection
only where the surface states that law (the settings-dialog and
device-panel fields); on mixer surfaces the wheel keeps scrolling
the page beneath the field.

A settings section that is not enabled is **grayed out**: every control
below its enable switch is disabled and rendered muted, and only the
enable switch stays active. The gray-out effect is defined once, in
`theme::disabled_text`; a control is disabled by having no interaction
handler, which iced reports as its `Disabled` status, and every widget
style renders that status with the one shared appearance.
A grayed labelled row dims its label with its control.
The settings dialog body and every settings-window page scroll in both directions.
A horizontal scrollbar appears only when the content is wider than the viewport, and the content then scrolls instead of clipping. The shared
primitives in `widgets/dialog.rs` (`section`, `check`, `radio_choice`,
`help`, `footer`, `guarded_footer`, `header`, the action buttons) build
this behaviour, so dialogs do not re-implement it.

Dialog action buttons are right-aligned in a fixed order. A settings
dialog shows one `Close`. A confirmation pair shows `Cancel` then the
confirming button, in that order.

Confirmation dialogs never use `Yes`/`No`.  The confirming button names the
action in one word (`Open`, `Load`, `Discard`, `Delete`); the other button is
`Cancel`.

### 1.2 Scene menu

The Options menu's `Workspace` submenu (§1.1) carries the scene file
actions. It contains:

| Item | Action |
|---|---|
| `Open Workspace…` | choose a `.tcscene` file and ask TCS to apply it |
| `Save Workspace` | save to the current file, or open Save As when there is no file |
| `Save Workspace As…` | choose a new `.tcscene` file |
| `5.1 Direct`, `5.1 → 4.0`, `5.1 Surround` | open the built-in direct surround layouts |

The file dialogs remember the last used folder in the GUI config. With no
saved folder they start in `Documents`, falling back to the home directory. A
scene written for another device model is refused. Opening or loading a scene
first shows an in-app confirmation: loading a scene will overwrite the current
mix, with `Cancel` and the action word (`Open` or `Load`).

The GUI config is saved automatically and is not part of the workspace submenu. The
GUI config holds only presentation state. It does not contain a copy of
TCS-state.

The factory layout entries list `5.1 Direct`, `5.1 → 4.0`
and `5.1 Surround`, in this order. A factory scene starts from a clean mixer rather than
the current one: routing, FX sends and returns, Reverb/Echo, EQ, dynamics,
mutes, solos and labels are initialised. Device clock, sample rate, references
and device-owned preamps are retained. Snapshots, layouts and groups are
TCS-state libraries and are not part of a scene; they are left unchanged.
TODO: whether a factory scene also resets those libraries is a TCS operation
to define. The 4.0
layout downmixes into the existing 5.1 sink rather than creating a new
sink.

Direct layouts map one source channel to the first available hardware-output
pairs. 4.0 maps Center and LFE to both front channels at 0.707, and maps the
surround pair to the rear pair.

`5.1 Surround` routes like `5.1 Direct` and additionally carries its view:
it hides every hardware input, every software playback except the six
surround playback channels, and every hardware output except the configured
surround output pairs, and it selects the two-row view. The user loads it
himself; enabling the virtual 5.1 output never loads it implicitly. A saved
workspace carries its hidden-strip set and row mode and restores both on
load; a workspace file without them keeps the current view.

Front L/Front R and Side L/Side R stay linked pairs; Center, LFE and Rear/Back
channels are mono where applicable. Linked user labels drop the L/R suffix
(`Front L` + `Front R` displays `Front`); a split pair displays the two
individual names. The used outputs form group 1. Factory scenes switch the
control strip to custom names, collapse the FX column and enable Matrix Mono
so the mono routing can be edited. Control Room assignments that use one of
the chosen output pairs are cleared. A factory scene has no file: `Save` opens
Save As so the user can keep it.

A scene contains the current mixer, labels, Control Room settings and
assignments, virtual-surround settings, the active Dim, Speaker B, Cue,
External Input and PFL states, and each output's Talkback receive flag. It
excludes the snapshots, layout slots, groups, GUI view and window state, undo
and redo history, open dialogs, transient selections, app preferences, the
unit's six device setups and the device serial number. Selecting a snapshot
slot exposes a name field below its Store action.

Menus
start below the top bar, so clicking the other top-bar menu switches to it
immediately on the first press; an expandable item's submenu opens on
hover, beside the item, without covering the main menu.

### 1.3 App settings

`Options > TotalControl`, the tray Settings entry and the `,` shortcut open
the settings window (§16.10) on the TotalControl tab. The window is a separate,
non-modal window: the mixer stays usable while it is open. The tab holds
BACKGROUND, DEVICE HANDLING, VU METERS and SNAPSHOTS sections, in that order.
BACKGROUND, VU METERS and SNAPSHOTS are settings specific to the TotalControl
GUI itself. DEVICE HANDLING and the OVR full-scale sample count are TCS
settings. The audio-performance rows and the virtual-surround outputs stand in
the Audio tab's AUDIO ENGINE section (§3.3), not here. Remote control
has its own tab (§1.4.3). Independent options are checkboxes, one-of-many
options are radio buttons.
Settings text does not scale with the mixer scale (§16.11.1). A page taller
than the window scrolls its body, and the scroll area reserves the thin
scrollbar's width on the right so an appearing bar neither moves the content
nor overlays it. Tooltips use the same text size as the page's text.

BACKGROUND has the keep-in-tray checkbox on tray hosts.
BACKGROUND has the autostart checkbox.
BACKGROUND has a `Dialog text size` listbox.
The listbox offers 12, 13, 14, 15, 16, 18 and 20 pt.
The default is 14 pt.
The choice is GUI config (STATE-SPEC §6).
One value drives every page of the settings window (§16.11.1).
It is the settings window's own value.
The mixer window and each debug log window carry their own text size (§1.1).

DEVICE HANDLING holds the always-init checkbox as its only option; the
checkbox is hidden on UC models. It is a TCS setting.

Section headers that would otherwise need a paragraph carry a short
tooltip instead. Permanent explanatory text belongs in the manual, never in
the page.

VU METERS has an `RMS bar release` dropdown (10, 15, 20, 25, 30, 40 dB/s
plus the unit's measured rate if different) and a `Default` button. The
choice sets the RMS bar release rate; the `Default` button selects the
unit's measured rate (2.7.1) in the dropdown, so the user sees what the
default is. The peak line keeps its own release. VU METERS then has a
`Peak hold time` text field in seconds, followed by the `OVR samples`
dropdown. Submitting the field applies the value, clamped to 0–20 s. The
default is the unit's measured hold, 2 s. VU METERS ends with the `RMS
+3dB` checkbox. The checkbox is on by default. On, the RMS bar and the RMS
numeric readout show the sine-normalised RMS level. Off, both show the
true RMS level. The row labels carry the tooltips; the controls carry none; the section
has no help text. These choices are GUI config (STATE-SPEC §6.1). The OVR
full-scale sample count is a TCS setting, not a GUI preference.

SNAPSHOTS has a `Do not load` listbox and three include checkboxes. The
listbox entries are `—` (the default), `Main Volume`, `Main/Phones volume`
and `Control Room settings`. `—` loads everything. `Main Volume` keeps the
current Main monitor level across a recall. `Main/Phones volume` also
keeps the current Phones monitor levels. `Control Room settings` keeps all
Control Room state across a recall. The include checkboxes are `Include
Room EQ` (on by default), `Include Groups` and `Include Record/Play` (both
off by default). Off, a recall leaves the named values unchanged. On, a
recall applies the stored values. All four preferences are GUI-local in
every mode. Changing one affects only this window. A recall from this
window sends the preferences to TCS as parameters of that recall. TCS
stores none of them.

### 1.4 MIDI and OSC settings pages

`Options > MIDI` opens the settings window (§16.10) on the MIDI tab.
`Options > OSC` opens the settings window on the OSC tab.
The menu items stand in the order `MIDI`, `OSC`, `Remote`.
Each page follows the settings behaviour of §1.1: changes apply as they are made, and a part that is not enabled is grayed out.
The pages carry controls and short labels only; the explanations live in the manual, Appendix C.
Option rows use the wider dialog spacing.

The MIDI page carries a master block and two sections.
The master block has no section heading.
It carries `Standalone MIDI`, `Enable MIDI Control` and `Show MIDI debug log`.
The master switches address the MIDI part as a whole, not a controller slot.
They stand in the generic area on the page surface above the controller tabs, in no tab page (§16.10).
The first heading carries no extra space above it (§16.11, level 3).
Each debug log is a floating window of its own, movable outside the mixer window; neither log is docked into a mixer window.
Log text stands at that log window's own text size, never at the mixer zoom and never at another window's size (§1.1).
Opening, resizing, moving or focusing a log window never changes the mixer window's size, position or zoom (§16.10).
`Show MIDI debug log` is checked while the MIDI log window is open.
Closing the log window with its window close unchecks the box.
The OSC log follows the same law with `Show OSC debug log`.
Each log window carries `Clear` and `Copy` buttons and no close button of its own; the window's own close closes it. `Copy` puts the log lines on the clipboard, newest first.
Switching OSC or the MIDI part off stops its traffic; the log window stays open until closed.

The MIDI controller section carries the controller selection.
Its heading names the shown slot: `Controller 1` to `Controller 4`.
Its heading carries the tooltip `Use a MIDI controller to control the mixer.`.

| Control | Form |
|---|---|
| Enable MIDI Control | checkbox, master switch of the MIDI part; enables the Controller section |
| Show MIDI debug log | checkbox |
| Standalone MIDI | checkbox, master block; the unit firmware gate |
| Master block | generic area on the page surface above the controller tabs (§16.10): `Standalone MIDI`, `Enable MIDI Control`, `Show MIDI debug log` |
| Controller tabs `1`–`4` | inner tab strip in the second row under the top strip (§16.10): the settings page the Controller rows below configure, with its `In Use` checkbox |
| MIDI In | listbox: `None` plus one entry per USB MIDI port and per port of the open unit |
| MIDI Out | listbox: `None` plus the same entries, for the selected slot's feedback |
| Protocol | listbox: the Mackie Control definition, for the selected slot |

While the MIDI part is disabled, every control below `Enable MIDI Control` is grayed out in the Controller section, Protocol options subsection included.
Their row labels (`MIDI In`, `MIDI Out`, `Protocol`) dim with their controls.
The Controller tabs are the page's inner tab strip in the second row under the top strip, in the same way as the ARC tabs (§1.4.1, §16.10): no frame and no rule.
The master block stands in the page-colour generic area above the tab row, joined to the selected top tab.
The dark backing stands behind the tab row only, extending a little above the tabs.
They stand on the dark backing with the top strip and around the page, showing between the tabs.
The selected tab takes the page surface and joins the page below.
The tabs select: `In Use`, the port and protocol rows, the Protocol options subsection and the assignment table.
The strip is wider than the section below it.
The page configures up to four MIDI controllers, one per slot.
Each slot is an independent settings page: its In Use state, MIDI In port, MIDI Out port, protocol and options are stored per slot and remembered when another slot is selected.
The tab strip selects the slot; the rows below it show and edit that slot's stored settings.
`In Use` activates the slot.
An active slot with MIDI In `None` receives nothing.
An active slot with MIDI Out `None` controls without feedback, and its channel block is not marked as the remote target.
Choosing a MIDI In port already assigned to another slot moves that port to the selected slot.
The MIDI In and MIDI Out listboxes show every USB MIDI port and the open unit's own ports, named `Card Name — MIDI 1`; cards without MIDI ports never appear.
The best candidates come first: devices whose name matches a definition, then the unit's own ports, then the remaining USB MIDI devices.
Nothing is hidden, so an unknown controller stays selectable.
The RME ARC USB never appears in either listbox.
The MIDI page carries no ARC controls.
The ARC USB surface has its own assignment tab (§1.4.1).
The protocol listbox carries only the Mackie Control definition for now.
The ARC definition never appears in the protocol listbox.
TCS serves the served unit's ALSA card id on the `midi` settings page ([`TOTALCONTROL-CLIENT-SPEC.md`](TOTALCONTROL-CLIENT-SPEC.md) §9).
The GUI matches its discovered unit ports against the served card id.
With `Enable MIDI` on, each active slot with a MIDI In port runs one controller instance with its own protocol and options.
Its feedback goes to the slot's MIDI Out port, which may differ from its MIDI In port.
Several instances run at once.
The Protocol listbox and the Protocol options section configure the selected slot; their stored values belong to that slot.
The `Standalone MIDI` checkbox writes the unit firmware gate
([`TOTALCONTROL-CONTROLLER-SPEC.md`](TOTALCONTROL-CONTROLLER-SPEC.md) §2.1).
It is independent of `Enable MIDI`: it addresses the unit
firmware, not a controller instance. It is enabled only where the
backend reports a decoded gate word (UCX, Fireface 802); families
without one, the classic family included, stay grayed. A failed
write reports the error and the checkbox keeps the device value.
The protocol listbox preselects by the rules of [`TOTALCONTROL-CONTROLLER-SPEC.md`](TOTALCONTROL-CONTROLLER-SPEC.md) §5.3; the choice is stored per device.
Every listbox entry names its hosting domain ([`TOTALCONTROL-CONTROLLER-SPEC.md`](TOTALCONTROL-CONTROLLER-SPEC.md) §2.1): a unit port is a device-domain entry and a USB port is a host-domain entry.
The menu always lists the full port set: the unit's ports (device domain) and this GUI host's USB MIDI (host domain).
Ownership is invisible.
The GUI presents and edits every entry.
Device-domain choices are TCS settings (STATE-SPEC §7.1).
A remote or standalone GUI's own-host choices are this GUI's GUI config (§6).

The Protocol options subsection carries the selected definition's presentation.
It is a subsection heading (§16.11, level 3) inside the Controller section, one level below its heading.
Its heading carries a tooltip naming the definition file: `Defined in <filename>`.
The subsection carries the definition's `options` array in file order: checkboxes, radio pairs, listboxes, headings and buttons, with group `requires` gray-out.
A group name inside the subsection is a plain label above its rows, in the primary colour at the dialog text size.
Every group label but the first carries extra space above it; the first follows the subsection heading, which already carries space below it.
The Key assignment table stands in the same subsection under its own plain label: one action picker per assignable control, when the definition carries an assignment table.
An assignment picker offers the definition's action choices; actions the model does not carry are marked unavailable.
Toggling a control applies immediately.
An unavailable definition shows its reason as an information-only line in the MIDI controller section.
The engine, the definition format and the Mackie mapping are in [`TOTALCONTROL-CONTROLLER-SPEC.md`](TOTALCONTROL-CONTROLLER-SPEC.md) and [`midi-controllers/MACKIE_MIDI.md`](midi-controllers/MACKIE_MIDI.md).

The OSC page has one section.
It carries no section heading.

| Control | Form |
|---|---|
| Enable OSC | checkbox |
| Show OSC debug log | checkbox |
| Protocol | `OSC 1.96` / `Global` radio buttons |
| Our IP | read-only line: the TCS host's IP address and host name |
| Input port | text field, default 7001 |
| Output port | text field, default 9001 |
| Remote IP | text field, default 127.0.0.1 |

The OSC listener runs in TCS, not in this GUI.
The OSC page edits TCS settings over the settings plane.
Every GUI presents the same OSC configuration.
OSC works with no GUI open.
The `Our IP` line names the TCS host.
TCS serves the value on the `osc` settings page.
A GUI never computes its own address for this line.
The port numbers stand in their own fields, so the `Our IP` value carries no port suffix.
A controller points at the `Our IP` address and the Input port.
A Remote client points at the same `Our IP` address and the Remote page's Port (§1.4.3).

While the OSC part is disabled, every control below `Enable OSC` is grayed out.
The port and address fields apply as soon as their content is valid (a port of at least 1024, a parseable IP address); there is no Apply button.
Feedback goes to the remote controller IP; while that address is loopback the receive socket stays on loopback, and any other address binds it on all interfaces so the controller can reach the TCS host.
The switch, protocol, ports and remote address are persisted in TCS settings.
The command line `--osc`, `--osc-mode`, `--osc-port` and `--osc-send-port` remain a development override.

The ARC USB surface is configured separately from the generic MIDI controllers.
Its enablement and device choice are the `arc` settings page in TCS, not entries in the controller listbox.
A GUI-owned ARC USB (a remote or standalone GUI's own host) is enabled and stored in that GUI's GUI config ([`TOTALCONTROL-CONTROLLER-SPEC.md`](TOTALCONTROL-CONTROLLER-SPEC.md) §2.1).
`Enable ARC` and `Device key` stand at the top of the `ARC USB Settings` tab (§1.4.1).
The ARC key and encoder assignments are edited in the same tab (§1.4.1).

#### 1.4.1 ARC tab

`Options > ARC` opens the settings window on the
ARC tab (§16.10). The tab is not modal and carries no
Close action of its own; closing the settings window closes it.
Changes apply as they are made.

The tab carries two inner tabs directly under the top settings strip
(§16.10), in this order:

| Tab | Contents |
|---|---|
| ARC and Function Keys | The device bank: the keys arriving through the served unit. |
| ARC USB Settings | The PC bank: an ARC USB forwarded by the unit, and an ARC USB on the host USB port. |

The inner tab strip is the tray settings tab strip (§16.10, §16.11).
The selected inner tab shares the page surface and sits directly on
the page below it.
Switching inner tabs never resizes the settings window.
The tab opens on the inner tab it was last shown on.
No inner tab is gated on a remote being present.
Both inner tabs are always offered.
The tab is available with no unit served.
Offline, it renders the ungated menu definition.
Offline assignments store in TCS and restore on the next serve.

The tab renders from the `arc` settings page's menu definition
([`TOTALCONTROL-CLIENT-SPEC.md`](TOTALCONTROL-CLIENT-SPEC.md) §9.1.5).
Element look and grey-out follow §16.11.
The `SysEx only` checkbox is writable.
The `ARC USB Settings` tab carries `Enable ARC` and `Device key` above its assignment columns.
`Enable ARC` is the switch of the host-USB ARC surface.
`Device key` names the ARC device for that surface.
The `Device key` field is editable only while `Enable ARC` is on.
The MIDI part's `Enable MIDI` switch does not gate this tab.
That switch gates only the generic controller instances of §1.4.
Keys arriving through the served unit execute regardless of both switches.

#### 1.4.2 Channel Layout tab

`Options > Channel Layout` opens the settings window on the
Channel Layout tab (§16.10).
It shows and hides channels per family and per controller slot.
The model, the columns and the storage laws are in
[`TOTALCONTROL-CONTROLLER-SPEC.md`](TOTALCONTROL-CONTROLLER-SPEC.md) §9.1.

| Element | Content |
|---|---|
| Family tabs | Inputs, Playbacks, Outputs |
| List columns | Channel; Name (User); Remote Controller; Hide; Color |
| Right panel | `Hide Channel in` checkboxes: Mixer/Matrix, MIDI Controller 1..4, OSC Controller 1..4 |
| Colour control | `Color (Name Field)` listbox: `white (default)`, `grey`, `orange`, `red`, `blue`, `green`, `yellow`, `pink` |

Edits apply at once to the selected channel.
Closing the settings window keeps the edits.
The assigned colour renders the whole strip in that colour: the card
takes the colour as its background tint. The channel name (T1, §2.8.2)
never takes the assigned colour.
The colour and the slot bits live in this GUI's workspace view in
every mode. A toggle changes only this GUI's mask and is sent
nowhere.
A channel in the active surface window shows its name in the remote tint
while the surface controls it (§2.8.2).

#### 1.4.3 Remote settings page

`Options > Remote` opens the settings window (§16.10) on the Remote tab.
The menu item stands below `OSC`.
The Remote settings are not part of the MIDI or OSC page.
One Remote configuration in TCS serves the TC GUI link clients and TM Remote clients.

The page carries two sections.
The Config section carries `Enable Remote Server`, `Our IP`, `Port` and `Clients`.
The User management section carries `Enable User Management`, the users table and the user edit row.
A slight space stands between `Enable User Management` and the users table.
A space stands between the users table and the user edit row.
No section heading repeats the window title.

| Control | Form |
|---|---|
| Enable Remote Server | checkbox, default on |
| Enable User Management | checkbox, default on |
| Our IP | read-only line: the TCS host's IP address and host name, with no port suffix |
| Port | text field: the stored Remote port |
| Clients | read-only line: the connected Remote client addresses |
| Users table | Name, Password, Rights and Submix columns |
| User edit | Name and Password fields, All/View/Submix radios, one Submix picker, Save and Remove actions |

The port binds at the next TCS start.
A running listener keeps its port.
TCS serves `Our IP` on the `remote_clients` settings page.
A Remote client enters that address and the Port value in its device list.
The Our IP and Clients readouts are information-only fields.
They stand dimmed in the secondary text colour.

With user management off, every Remote fetch carries full rights.
The user list has no effect then.

With user management on, a Remote fetch needs a listed user with a valid token.
An unlisted user gets no connection.
An empty user list accepts no Remote at all.

The Password column shows masked bullets only.
Selecting a user fills the Name and Password edit fields.
The Password field shows the stored password when TCS stores one.
A hash-only legacy entry fills an empty Password field.
A blank Password field on Save keeps the existing password.
Typing a new name and saving creates that user.

Each user carries at most one submix.
The Submix column shows that one factory pair name.
The Submix picker offers the imported submixes by factory pair name.
The picker order is TC display order.
Submix rights require exactly one selected submix.

While the Remote server is disabled, the Config rows below `Enable Remote Server` and every User management control are grayed out.
While user management is off, the users table and the user edit controls are grayed out.
The Remote tab edits TCS settings over the settings plane.
The tray settings binary's Remote tab is report-only (§16.10).

### 1.5 Quick view

Quick view shows one source strip and one destination strip at a larger
strip scale, with a picker above each. Each picker is the central
picker (§1.1) with a centred face at the strip width.  The strips use the same
`strip_params`, channel templates and titles as the Mixer, including a
linked pair's combined name and split meter.  A strip's slideouts in
Quick view are the same slideouts as in the Mixer, scaled with the
strips — the EQ slideout included, its hamburger menu floating over
the panel anchored at the hamburger as in the mixer rows (§4.2).

The source list follows each input and playback pair's link state: a linked
pair is one entry; a split pair contributes its two mono channels.  The
destination list does the same for output pairs: a linked pair is one
stereo bus; a split pair contributes its two mono buses, and choosing one
sets the selected side.  Changing a link state updates the list and the
current title.

### 1.6 About dialog

The brand lockup in the top bar (mark and wordmark) opens the About dialog: a
modal over a dimmed scrim, anchored below the top bar (§16.11), closed by
`Close`, `Esc` or a click
outside the card. It shows the product name `TotalControl GUI`, the
distributed revision (`0.1`, `0.2`, … with a trailing `.0` removed), the build
identifier, one line naming the device it is driving and that device's state
(`disconnected`, `simulated`, `class-compliant` or `proprietary`), the
repository link and the shortcut table. The state is derived live from
whether a unit is served. It is never a saved setting. With no unit served,
the window title names no unit and shows `(disconnected)`.

The build identifier is `<git hash>[-dirty]-<UTC build time>`, stamped at
compile time. `dirty` marks a build from a working tree with uncommitted
changes. The same string is printed by `TotalControl-GUI --build-id`, which
exits without opening a window or taking the single-instance lock.

### 2.0 FX fader

Every strip on a unit with an FX bus carries a second, thin fader at the top
of its right-hand control column.  The T / gear / EQ / D column starts
directly below that fader, as high as the strip allows; spare height stays
below the column, not between the fader and the buttons.

The symbols sit on one grid shared by all strips.  Every strip has a main
fader.  The column holds the symbols the channel can have, in the fixed
order `T`, settings gear, `EQ`, `D`, above the collapse button.  The UC
has `T` and the gear; the UCX adds `EQ` and `D` on inputs and outputs.
Software playback has `T` and the gear.  The `T` tab opens
TotalControl's stored trim on inputs and playbacks.  The host
application's `T` is its Trim Gain mode, which synchronises all routings
of one channel.  TotalControl has no equivalent mode.  A hardware output without
`T` keeps an empty `T` slot so the gear, `EQ` and `D` stay on the shared
grid.

The five overlay rows — collapse, `D`, `EQ`, settings gear, `T`, from
the bottom — are five slots of one height (`tab_h`, 22 px at scale 1),
`tab_gap` (6 px at scale 1) apart, anchored at the level-readout row:
the collapse slot is centred on that row, and the `D` slot stands
directly above it, second from the bottom.  The collapse button is
drawn at the level row's height, centred in its slot.  A slot a
channel lacks keeps its height and its place.

| Strip | Fader | Register | Fill |
|---|---|---|---|
| Input | FX send | `NN01`, 0.1 dB | orange |
| Software playback | FX send | `0x47A0` family, linear, `+0x41` mirror | orange |
| Hardware output | FX return | `NN03`, 0.1 dB | green |

Both faders slide in a dark fader slot of the same width.  The slot fill
carries the send/return colour as it is raised, so an untouched control shows
no colour at all.  The thin FX fader has no level marks and no ruler: no tick
marks, no 0 dB reference tick; only its coloured slot fill and cap are
drawn.  The thin FX fader's track is centred on the centre of the tab
stack's face below it (§2.4), not on the narrower glyph box.  Every thin,
scale-less fader is muted in one manner: its cap rests in the secondary
text gray, and its coloured fill is the send/return colour blended
toward that same gray.  This holds for the strip FX faders and for
the FX panel's volume sliders alike.  The muted cap reads on both
the normal and the active channel surface (§2.7.2 keeps the main
fader's light cap).

The main fader's value sits in the strip's bottom row, centred on the fader
track; the collapse button sits at the right edge of that row, centred in
its tab-height slot on the row's centre line.

Dragging a fader or knob keeps the ordinary pointer; the grab hand is not
used, since it covers the values it hovers over. A Matrix cell also keeps the
ordinary pointer on hover; the vertical resize cursor appears only while a
cell drag is in progress.

### 2.1 Knob appearance

- Every knob has the same near-black face, a step darker than the strip card,
  so its rim and arc read as colour against the card.
- On every knob, the readout stands centred on the disc centre in both
  directions: horizontally on the disc centre, and vertically as a block
  (one line centred on the centre, or two lines centred as a pair). This
  holds for plain, truncated, unit, two-line and scaled knobs alike. The
  unit glyph of a unit knob is the only knob text off-centre: it stands
  low in the disc by design.
- A knob inside a slideout panel (EQ, Dynamics, Trim, Settings) is
  truncated when the layout document's `slideouts.knob_truncated`
  is on: its disc is cut along the chord between the sweep's ends,
  so only the part under the arc is drawn and the bottom segment
  below the chord is absent. Its row is shorter by exactly that
  segment, `r·(1 − sin45°)`, and the saved height goes to the plot
  (§4.4). Strip knobs and FX column knobs always draw the full
  disc.
- A **unit knob** is the second slideout knob type: it always draws
  the full dark disc face, truncated or not, out to the outer edge of
  the rim outline: the black circle is as wide as the gray arc's
  outline. Its readout stands
  vertically centred on the disc centre, as on every knob; its unit
  prints in the label style low inside the bottom of the circle,
  under the value, clear of the centred readout so the two never
  collapse into each other. At the bottom only the black disc is drawn: no rim and no
  arc segment stands there; the rim remains the arc through the
  top. Its row takes the full knob box (§2.8.8).
- Every interactive knob draws a faint full-range track and a value arc from
  the range minimum, or from top centre for pan and balance. The faint track
  and every value arc use one width, and the value arc is centred on the knob
  rim.
- An always-on coloured outline is not used.  The full-range track stays
  neutral; colour appears on an arc only while the control is live.
- The default arc colour is white. Semantic colours are:
  - input gain: orange;
  - EQ gain: red, green and blue for bands 1–3;
  - pan and balance: accent colour;
  - dynamics: solo colour.
- Frequency labels are compact: `20`, `120`, `1k`, `1.5k`, `10k`. There is at
  most one decimal and no unit suffix; the row label supplies the unit.
- Label size is 15 px for 1–4 characters, 11 px for 5–6, and 11.5 px for longer
  frequency labels.

#### 2.1.1 Knob readouts

A knob prints one or two values in its face. The primary value is the top (or
left) one. The primary value is the default knob position. A knob with two
readouts keeps both values visible at every value, including when the values
are equal or both at a range limit.

Hovering a knob brightens its rim only slightly, by a blend toward the
secondary text gray. At rest the printed lines take the secondary text
colour. The value arc and tick keep their functional colour
and stay fully visible over the rim. With two readouts, each printed line is its
own hover target: the line under the pointer is drawn at full opacity and the
other line is dimmed. The highlight follows the pointer and is not a
selection.

The rim, the value arc and the face outside the readout text are the
whole-knob target.

| Pointer over | Wheel adjusts |
|---|---|
| rim, value arc or empty face | every value, by the same step |
| primary readout | only the primary value |
| secondary readout | only the secondary value |

The wheel keeps its existing step, limits and Shift+fine behaviour for the
targeted value. The knob position drives the angle, tick and value arc. A
channel element can define another position; §3.2.1 defines the linked input
gain knob. Dragging, clicking and double-clicking remain whole-knob gestures
and never act on one readout. A one-readout knob has no readout distinction:
the whole knob is the target.

### 2.2 On/off controls

An on/off switch sits at the left of its row when the row has a label. This
applies to Dynamics, Auto Level, Reverb and Echo.

Every on/off button in a slideout takes the stereo button face: a dark face
with no fill, an orange outline and orange label while on, and secondary
text while off. This is the one face for every slideout on/off button — the
EQ, DYN, Auto Level and low-cut buttons, and every future slideout on/off
button. A slideout choice button (a slope, a band type) takes the same dark
face with its own section or band colour as the outline and label while
chosen. No slideout on/off or choice button takes a filled face.

No channel strip control and no slideout control carries a tooltip.

### 2.3 Labels and alignment

- Related controls and values share a row or column. A control under another
  control uses the same column width and alignment.
- A column of knobs shares one vertical centre line. A secondary readout such
  as the Echo BPM sits at the underside or the right of its knob without
  moving the knob off that line.
- Ordinary nouns in slideouts are lowercase: `gain`, `attack`, `compressor`,
  `auto level`.
- The minimum gap between distinct controls is `theme::SPACE_TIGHT`
  (2 px at scale 1).
- A knob and its label use `theme::KNOB_LABEL_GAP`. The `attack` label and
  its knob are the reference distance.

### 2.4 Tab appearance

- The settings gear is a 20×26 tab with a 14 px glyph.
- Trim, EQ and Dynamics use the 20×22 tab with a 13 px glyph.
- A slideout tab shows only its glyph at rest.  Hover gives it a face one
  step lighter than the open face and still darker than the channel surface.
  An open slideout keeps the darker face behind its tab.  When a face is
  drawn it extends from the 20 px column to the complete right edge of the
  channel; the glyph is centred on the complete face, including the extended
  part.  The channel minimize button follows the same right-edge rule: its
  glyph is centred on its face and the face reaches the channel's right edge.
- The T, EQ and D tabs keep their glyph only, in orange, while their setting
  is active and the slideout is closed: trim below 0 dB, any EQ slideout
  section active (EQ on or low cut on), or any Dynamics slideout section
  active (Dynamics on or Auto Level on).
  While the slideout is open the tab carries no orange; the
  panel's own on/off control is the single indication. That control uses the
  orange highlight while it is active: the EQ button when EQ is enabled and
  the Dynamics ON button while dynamics is on. The gear tab only marks the
  open panel.
- Outlines belong to buttons, not slideout tabs. A slideout tab never draws
  a button outline or a copy of the panel-open marker. Hover brightens the
  glyph and adds the lighter hover face, but never uses orange.
- The T, gear, EQ and D tabs keep the same fixed slot with the slideout open
  or closed. Only the panel grows beside them; the tabs themselves never
  move.
- The glyph is centred on its face before and after opening.

### 2.5 Control sizing

There are two sizing families, one per surface:

| Surface | Standard control height at scale 1 |
|---|---|
| Channel strip (`M`/`S`/`CUE`) | 20 px |
| Channel strip (submix box) | 19 px |
| Channel strip overlay slots (`T`, gear, `EQ`, `D`, collapse) | 22 px |
| Settings slideout (buttons and dropdowns) | 20 px (the front button height) |

Every button face in a slideout panel takes the front button height and font:
`BUTTON_H` (20 px at scale 1) and `TEXT_STRIP_BUTTON` (12 px at scale 1), the
`M`/`S`/`CUE` face size.
Header buttons, section-row buttons and panel buttons and dropdowns
alike take both.
A button's label stands centred on both axes inside its face: the
button widget places content at its padding corner, so every button
carries a centred-label helper (fill box, centred, line height equal
to the font size), never a raw text element.
Exceptions: the collapse (minimize) button, lower, occupying its slot;
a button with two text rows, two rows tall;
the control strip buttons, scaled-up versions of the front buttons (§2.5 table, sidebar Control Room panel).
The overlay tab slots (`T`, gear, `EQ`, `D`, collapse) keep their slot height.
In a slideout panel, neighbouring button faces keep a minimum distance of
one pixel more than the strip row gap (`ROW_GAP` + 1: 2 px at scale 1), and
the lowest button keeps that distance as its guard from the panel edge.
The strip face keeps `ROW_GAP`; the larger minimum is slideouts only.
The top separator rule of a settings slideout stands one slideout row
gap (`slideouts.row_gap`: 4 px at scale 1) below the buttons row, and
the strip funding (`middle_h`/`strip_h`) keeps the unaligned stack
below it at least that far under the rule. Every separator rule takes
the border colour, the same on input, playback and output panels, and
extends halfway from the content width toward each strip edge. The
bottom separator rule on hardware outputs stands the same gap over the
top button of the talkback/loopback group.
Standard controls use one width per stack or panel: a single button spans it;
a pair in one row splits it with one gap. Menu rows share the menu width.
Black button faces use a raised near-black, one step lighter than the page
and rail black.  Engaged channel `M`, `S` and `CUE` buttons are outlines, not
filled pills: the face stays dark, and the border and text take mute blue,
solo yellow or cue green respectively.
An outline button's border is drawn over the button's outer edge, inside
its bounds: the outline never enlarges the button beyond its face.
Slideout tabs (`T`, gear, `EQ`, `D`) and the channel minimize button keep
their fixed glyph column; their faces extend to the channel's right edge
(§2.4). Compact navigation and utility buttons keep their own fixed or
label-sized size. A strip's `M`/`S` pair (hardware inputs and software
playback) or `M`/`CUE` pair (hardware outputs, including Control Room
channels) shares the strip's control width; an output never shows `M` alone.

- The strip's submix box spans the strip width at the strip height, with the
  bus name vertically centred at the left and the arrow at the right.
- The dB readout under the main fader has its decimal point on the fader
  track centre line for every value and has
  no unit suffix; the numeric scale is printed inside the VU element, and
  the level marks run from its right edge to the track. The numeric strength
  readouts take the secondary text colour. The dB readout sits slightly
  brighter, partway toward the primary text colour. The collapse
  button sits at the right edge of the readout row.

### 2.6 Pointer gestures

Dragging a fader or knob changes it; the scroll wheel nudges it. Holding Shift
reduces the movement for fine adjustment; this applies to faders, knobs,
matrix cells and EQ handles. A press captures the pointer until release, so a
drag continues when the pointer leaves the control or the window.

The wheel step for a dB level follows the RME fader curve. The normalised
fader position is `p` in `0 … 1`, with `f = p × 1023`. The level in dB is
`0.0320855615 × f − 26.8235294118` at `f ≥ 649`. The level in dB is
`−f² / 11033 + 0.1497326203 × f − 65` at `f < 649`. One wheel notch moves
`p` by `8 / 1023`. One notch is therefore about 1.2 dB at the bottom of the
throw. One notch is about 0.6 dB at −20 dB. One notch is about 0.3 dB at
and above the −6 dB knee. Holding Shift divides the step by four. A
trackpad pixel counts as one twentieth of a notch on faders and knobs. A
trackpad pixel counts as one fortieth of a notch on matrix cells. The law
applies to every fader: channel faders, FX send and FX return faders, and
the FX section volume faders. The law applies to the dB knobs: Trim, FX
send and FX return. The law applies to matrix cells. Page scrollbars keep
the ordinary scroll step. The pitch slider keeps its step and has no Shift
fine mode (§3.3). The Control Room level controls keep their 101-value
grid (§11.3). Drawing and dragging keep the tapered position map; only the
wheel steps in `p`.

A double click on a channel fader toggles it between 0 dB and the bottom: a
fader already at 0 dB goes all the way down, any other position returns to
0 dB. A double click on a knob, FX fader or EQ handle resets that control to
its default. A double click on the dB readout opens a numeric entry field. A
double click on a channel name starts a rename, on the strip background
collapses the strip, and on a Matrix cell toggles the cell between off and
unity. Ordinary push buttons act once per click and have no separate double
click.

When a collapse starts on a channel with an open slideout, the slideout
closes first; the width tween starts after the panel has finished sliding
away.

### 2.7 Meters

#### 2.7.0 Update rate

A meter-only frame runs at 15 Hz (67 ms) while a level moves and at 10 Hz
while a live level is steady.  Drags and slideout animations keep the 33 ms
interaction tick, so their motion stays as smooth as before.  The tick while the window is hidden is 4 Hz, at rest 10 Hz, and
the numeric strength readouts refresh at 5 Hz (every 200 ms), matching
the host application's numeric renewal: its 50 fps timer renews the
numeric text every 10 frames.

The meter ballistics are time-based and per device (2.7.1), independent of
the tick.  Slideout and flyout animations are time-based
too, so their speed does not depend on the refresh rate.

#### 2.7.1 VU meter element

The VU meter is one element.  Its channel spans the complete element height.
The OVR segment occupies the top of that channel, inside the element bounds;
no part of the element is drawn outside them.  The level scale runs from
-65 dB at the bottom to +6 dB at the top over the complete channel height,
behind the OVR segment.  A mono or split channel shows one centred bar just
wide enough to cover the level text; a linked pair shows two bars with a
small gap, one per channel.  Each bar measures its own channel.  The level
labels are centred in the VU element whether it carries one bar or two.

- an **RMS bar** with a slow time constant, coloured in three bands: green
  below -3 dB, yellow from -3 dB to 0 dB and red above 0 dB;
- a **peak line** with zero attack, held for a fixed two seconds and then
  decaying; its colour follows the same green/yellow/red bands;
- the **OVR segment** at the top, which lights after three consecutive
  full-scale samples (the global default).

The VU well is one shade darker than the channel card; it is not a separate
black panel.  The numeric level text is centred in the VU channel at 60, 40,
20, 10, 6 and 0.  There is no +3 text label.  The labels use a light grey one
step below the primary text tone.  The bars are opaque; a raised bar may
hide the labels underneath.  The VU element has no level stripes or tick
marks.

Peak hold applies only to the peak line. The RMS bar is never held; it
continues to follow the RMS value. The whole region above 0 dB is red. The
bar follows the sine-normalised RMS law with the `RMS +3dB` setting
on (1.3): a full-scale sine reads 0 dB
on the bar, and programme whose true RMS is within about 3 dB of full
scale enters the red section above 0 dB. The peak line follows the true
peak word and reaches 0 dB at full scale. There is no separate red guide
across the meter bar.

The numeric strength readout derives from the same display levels as
the bar and the peak line, through the one conversion in
`rms_display_level`: in `rms` mode it prints the RMS display level the
bar draws; in `peak` mode it prints the raw peak word. With the `RMS
+3dB` setting on (1.3), the RMS display level is the sine-normalised
RMS level. With the setting off, it is the true RMS level. The snapshot
carries true RMS and the raw peak word; no producer applies its own
normalisation or hold. The peak line's hold and fall are the canvas's
law (`advance_bus`), applied to the raw peak word.

The ballistics follow the host application's meters for the device,
measured on its own screen:

| Device | RMS bar release | Peak hold | Peak line release |
|---|---|---|---|
| UC | 25 dB/s | 2 s | 15 dB/s |
| UCX and devices not yet measured | 10 dB/s | 2 s | 10 dB/s |

On the UC the bar's 25 dB/s is the rate of the device's own RMS
integrator; the reference keeps that rate below the RMS word's floor.
The RMS bar release is user-configurable through the VU fallback setting
(1.3). The peak hold is user-configurable through the `Peak hold time`
field (1.3); the table gives its default per device. The peak line release
is not configurable. The OVR
segment lights after the configured number of consecutive full-scale samples.
The OVR sample count is a TCS setting (1–15, default three), not a dB
threshold and not a per-channel value. The device's OVR count field spans
0–15; TotalControl exposes 1–15, while the host application exposes only 1–10.
The OVR flag itself is one generic law applied unconditionally by every
meter producer, on every device and backend: the device's own over feed
when the backend carries one, or a peak at or above -0.1 dBFS. No producer
gates the law on the device; a backend supplies only its feed value.
If the device disconnects, the meters fall to silence with the normal
release instead of freezing at their last reading.

Input and playback meters are pre-fader and post-trim: the trim changes the
reading, the send fader and selected submix do not.

Every meter reads one of two device taps. The standard tap is the
device's pre-effects pages. The Options `post fx` switch (the host
application's View Options `Post FX`) reads the post-effects pages for
inputs and outputs instead; playback has one tap and reads the same
either way. The switch is GUI-local presentation state, shown only when
the backend carries both taps. A backend with one tap supplies the
standard tap only, and the switch is not offered. The tap selection is
one law in the GUI: the drawn bars and the numeric readouts read the
same tap.

Hardware output meters read the device's output pages: the standard
tap reads the pre-effects output page and Post FX reads the post-effects
output page (UCX §13). The Fireface UC and
UCX take both the RMS bar and the peak line from their hardware meter
pages. The UC's device output RMS words are post-fader and already include
the row fader: AN1..AN4 use the flag-page bank and AN5/6 through ADAT7/8
use the data-page header. TotalControl displays them directly and applies
the row mute. The peak line and OVR block come from the device's output
record for all output rows.

The UC meter page and word layout are in
`FIREFFACE-UC-PROTOCOL-SPEC.md` §12. On the UC a zero RMS power word at the
floor falls back to the peak word's sine equivalent (`peak / sqrt(2)`); the
red band above 0 dB on playback and output rows follows the output record's
OVR count.

#### 2.7.2 Fader scale

The fader scale uses the same -65 dB to +6 dB range as the VU element, so
each VU label and the matching fader mark share one vertical centre line.
The scale has an unlabelled green tick at -3 dB and a red tick at +3 dB.
Each tick occupies 60% of the span from the VU element's right edge to a
little under the fader cap, anchored at the cap end; its left end stays clear
of the VU.  The green and red ticks are half the length of the other
graduations and share the same right end.  The 0 dB graduation is slightly
whiter and is repeated just right of the fader slot.  The cap covers the line
at its current level. The cap centre line is dark grey, aligns with the tick,
spans the complete cap width and is twice the thickness
of the other cap ridges (2 px at zoom 1).  The two outer ridges are inset from
the cap ends and lighter than the centre line.  The cap has a physical half-height, so its centre
stops at -64.5 dB at the bottom of the track.  The position below that
selects the -65 dB value, shown as inf; the shared scale mapping keeps the
VU labels and fader marks on the same line.

A drag position whose converted level is strictly within 0.06 dB of
0 dB publishes exactly unity. The pixel detent around the widget's
default value remains as a drag feel aid.

The narrow dark groove under the cap is the **fader slot**.  The channel
fader and the thin FX fader use the same slot width: 4.3 px at zoom 1.  The
slot is slightly lighter than the page black.  The channel fader's fill
below the cap is only slightly lighter than the channel surface, so the level
is visible without a bright white rail; the cap stays light.

### 2.8 Channel layout model

The executable template schema and the layout preview are defined in
[`TOTALCONTROL-CHANNEL-TEMPLATE-SPEC.md`](TOTALCONTROL-CHANNEL-TEMPLATE-SPEC.md).

#### 2.8.1 Definition and sources

A strip is described at three levels:

| Level | Meaning | Defined by |
|---|---|---|
| Channel kind | input, software playback, hardware output | `ChannelKind` |
| Channel template | a kind plus its linkage and optional elements: input mono, playback stereo, output mono | `standard_elements` in `totalcontrol-layout` |
| Channel | one instance: AN1, SW1/2, OUT3, MAIN | the runtime channel list |

The layout definition has a global default and optional per-device
overrides.  One set of dimensions, visual tokens, colours and templates
applies to every strip of a unit; a per-device override may replace parts of
that set for one model or device family.  The definition is installation
configuration, not TCS-state or GUI config. TCS-state stores the layout
preset contents and names. The GUI config stores the active layout
reference and the channel visibility/collapse state, not the geometry,
colours or templates.

Device capabilities are authoritative.  A template may contain only elements
the connection can use: a unit without the FX bus, EQ or Dynamics uses a
template without those elements, and an override cannot add them back.
Unsupported elements are not drawn and have no action; a per-device template
may arrange the supported elements but cannot add an unsupported one.

Three sources answer three different questions:

| Question | Source |
|---|---|
| What must hold: rules, invariants, element vocabulary | this specification |
| What the values are: dimensions, font sizes, colours | `LayoutMetrics`, `VISUAL` and `ColorScheme` in `ui/totalcontrol/totalcontrol-layout/src/lib.rs` |
| What a user changed | `$XDG_CONFIG_HOME/totalcontrol/gui-layout.json` |

This section states the rules and does not repeat the values, so a tuning
change touches the code and its generated files only.

The schema at `docs/schema/gui-layout.schema.json` mirrors the values for
editors and is kept identical to the code by a test.  The example at
`docs/examples/gui-layout.json` is written from the built-in defaults by
`channel-preview --example`; it is a snapshot and a regression fixture, not a
second source.  The layout preview and the runtime both read the user
document; the runtime falls back to the built-in layout when none loads.  The
document's colour categories are installed into the runtime theme at startup;
the tones derived from them stay in code.

#### 2.8.2 Grid and scaling

A channel is a three-area (Top, Middle, Bottom) by three-column (Left,
Centre, Right) grid.  An element is named `ACr`, where `A` is the area, `C`
the column and `r` the row within that area; `r` is omitted when the area has
one row.  `TC1` is the name, `TL3` the left button of the third Top row and
`MR4` the fourth element of the right Middle stack.

The shipped strip is 90 px wide and 360 px tall at zoom 1.0.  The Top, Middle
and B1 rows use a content box inset on the left, right and top; there is no
bottom inset.  B2 spans the full card width at the bottom edge.  The
slideout-tab and minimize faces are the right-hand exception: their glyphs
stay in the content box, but the face extends through the right padding to
the card edge.  The collapsed strip is a separate narrow layout.
Neighbouring strips in a mixer row are separated by `geometry.strip_gap`
in the layout document (default 5).

Strip dimensions, font sizes and the inter-strip gap are multiplied by the
UI scale; the strip's aspect ratio is invariant.
The vertical row gaps, the page padding and the scrollbar widths are fixed
at every scale.
The fit scale is derived from the window height and the row mode.
The top bar's height is a fixed term in the fit budget, sized by the
dialog text size (§1.1); it does not scale with the fit scale.
The fit scale makes the mixer rows fill the available vertical space
exactly.
The fit scale is clamped to `0.375..3.0`.
Below the clamped minimum the mixer page scrolls vertically.
There is no manual zoom control.
Ctrl+wheel over the mixer steps the content scale by a factor of 1.05.
Text scaling is specific per window.
Ctrl+wheel over the settings window steps that window's text size to the next offered size.
Ctrl+wheel over a debug log window steps that log window's own text size.
Ctrl+wheel over the mixer window's top bar steps the mixer window's dialog text size: the top bar and the menus and modals hosted in the mixer window.
No other window's text size changes.
A dialog window's wheel step never changes the mixer scale, the sidebar scale or any window size.
The `Dialog text size` listbox in the settings window sets the settings window's size.
The surface under the wheel decides what zooms.
Ctrl+wheel zoom sets the zoom floor: an absolute content scale,
clamped to `0.375..3.0`.
The UI scale is the larger of the fit scale and the zoom floor.
An unzoomed mixer has no zoom floor.
The fit scale then follows every window resize live, up and down.
A resize never shrinks content below the zoom floor.
The page scrolls while the window is smaller than the content.
When a growing window's fit scale reaches the zoom floor, the zoom is
absorbed: the floor clears and the content follows the fit scale.
No empty vertical space is visible at any window size.
Zooming out by Ctrl+wheel stops at the fit scale of the current window.
The Ctrl state is read from the X server keymap when one answers.
Wheel zoom therefore also works while the window is unfocused.
The Shift state is read from the X server keymap when one answers.
Shift+wheel keeps its fine step while the window is unfocused.
Wheel gestures read the physical modifier state.
Tracked modifier events refine the state while the window is focused.
A zoomed-in mixer scrolls instead of overflowing silently.
The right sidebar draws at its own scale.
Only Ctrl+wheel over the sidebar changes the sidebar scale.
A window resize never changes the sidebar scale.
The sidebar width is fixed at 162 logical pixels times its scale.
It has no resize drag.
The Options, device and Assign popup menus draw at the
mixer window's dialog text size; their placement follows the top bar's dialog scale.
They do not follow the fit scale or the zoom floor.
Wheel over a fader track, a knob, the pitch slider, a matrix cell
or an EQ handle adjusts that control.
Wheel over the strip dB readout adjusts nothing.
The readout is display only.
A drag whose release was lost clears itself when no input arrives
for over 400 ms and the pointer is gone from the widget.
Hovering over a fader track brightens its cap slightly.
The hover brightening is below the drag-lit cap colour.
Wheel input during a stuck drag moves the cap with the wheel.
The recovery applies to faders, the pitch slider and matrix cells.
A row's horizontal thumb appears only when that row's strips are wider
than that row's viewport.
The page keeps a bottom padding below the last row's channel band.
The Control Room section title has an opaque face where it rides
over the outputs title.

Rows are separated by a gap.  The Centre column is the reference centre line
for the Top rows and the Bottom readout.  Columns are centred on their own
line.  An element that is absent keeps its row, so an element below it does
not move.

Channel elements never overlap, and every part of an element is inside its
own bounds.  The VU bars and the level text are inscriptions rather than
controls: the moving VU wash and the fader cap may cover them.

The VU element and the channel fader share one vertical dB scale and always
have the same top, bottom and height.  The vertical centre of each VU level
label is on the fader mark for the same level; a label at 60 and the fader
mark at 60 are the same line.

When vertical space is short, the VU element and the channel fader are
scaled down together by the same factor; their level scales stay aligned and
no other element changes size.

#### 2.8.3 Vertical rows

| Ref | Element | Column |
|---|---|---|
| T1 | channel name and type tag | C |
| T2 | pan or balance knob, or `MONO` | C |
| T3 | `M`/`S` pair, or `M`/`CUE` pair | L / R |
| M1 | channel strength readouts, L and R | L / R |
| M2 | VU, fader and right-hand stack | L / C / R |
| B1 | dB readout and collapse button | C / R |
| B2 | submix selector, input and playback only | C |

The rows plus their gaps and the top padding fill the card height; there is
no bottom padding.  M1 has two readout cells that match the T3 buttons, but
is drawn as text only.  The VU element, fader track and FX fader all start at
the top of M2.  The VU OVR segment is inside the VU element at its top.  B1
sits directly below M2 and the fader track ends above it, so the cap never
covers the readout.

B2 is a full-width bar flush with the card's bottom edge and clipped by the
card radius.  A hardware-output strip has no B2 and leaves that row and its
gap empty, so B1 keeps the same height on every channel kind.

A channel in the active MIDI remote's window shows its name (T1) in the
remote tint, a brown tone, in both the expanded and the collapsed layout.
An assigned colour (§1.4.2) tints the card only. It never colours the
name, in or out of a remote window.
The tint marks the channels the surface currently controls, like the host application;
it is not a selection and does not change on hover. The window and the
remote are defined in
[`TOTALCONTROL-CONTROLLER-SPEC.md`](TOTALCONTROL-CONTROLLER-SPEC.md) and
[`midi-controllers/MACKIE_MIDI.md`](midi-controllers/MACKIE_MIDI.md).

#### 2.8.4 Horizontal columns

| Element | Position |
|---|---|
| VU element | left column, labels centred |
| fader track | centre column, centred on the content centre line |
| fader slot | inside the track |
| fader cap | centred on the slot |
| right-hand control column | glyph column in the content box, faces to the card edge |
| pan or balance knob | centre column box |
| T3 buttons | left and right cells |
| M1 readouts | the same cells as T3, text only |
| B1 collapse glyph | right column, face to the card edge |
| B2 submix selector | full card width |

The lane between the VU element and the fader track carries the level marks;
each mark occupies a fixed fraction of the lane-to-cap span, anchored at the
cap end and clear of the VU.  The level labels are centred in the VU channel;
the moving bars cover them.

A linked pair draws two bars with a gap; a split or mono channel shows one
centred bar just wide enough to cover the level text.  The labels stay
centred in the element in both cases.  The OVR segment occupies the top of
the VU element, inside its bounds; the level scale runs the full element
height behind it.

M1 is drawn as text only.  Each readout has a fixed-width text field.  The
field width is the rendered width of the widest reachable readout string in
the readout font.  The field is centred on the T3 button above it.  The text
is left-aligned in the field, with the minus slot reserved for positive
values.  Every readout string starts at the same horizontal position.  The
left cell is
the left channel and the right cell is the right channel; no `L` or `R`
prefix is printed.  The cell width accommodates `-99.9`.  Values of magnitude
100 and above omit the fractional part (`100`, `120`, `-150`).  Silence, and
anything below the unit's -150.5 dBFS floor, reads `-∞`.  The values refresh
every 0.2 s; the VU bars continue at the meter tick rate.  B2's label is
always centred on the channel width and the arrow sits at the right edge.

#### 2.8.5 Right-hand stack

The right-hand column starts level with the top of the VU element and the
fader track.  It holds:

| Ref | Element | Present on |
|---|---|---|
| MR1 | FX send or FX return fader | every strip with an FX bus |
| MR2 | `T` trim tab | inputs and software playback |
| MR3 | settings gear | every strip |
| MR4 | `EQ` tab | inputs and outputs whose connection supports EQ |
| MR5 | `D` dynamics tab | inputs and outputs whose connection supports Dynamics |

The glyph column keeps its glyphs in the content box; the `T`/gear/`EQ`/`D`
tab faces and the B1 minimize face reach the card's right edge.

The FX fader has no level marks and no ruler: no tick marks, no 0 dB
reference tick; only its coloured slot fill and cap are drawn.  The FX fader
is followed by a gap, and the tabs below it are evenly spaced.  A missing tab
keeps its row where a later element depends on it: an output gets an empty
MR2, so the gear and the device tabs stay on the input grid.

#### 2.8.6 Channel kinds

| Ref | Input | Software playback | Hardware output |
|---|---|---|---|
| T1 | name | name | name |
| T2 | pan | pan | balance, when the backend supports it |
| T3 | `M` `S` | `M` `S` | `M` `CUE` |
| M1 | text-only L/R readouts | text-only L/R readouts | text-only L/R readouts |
| ML | VU element, labels centred | VU element, labels centred | VU element, labels centred |
| MC | fader and cap | fader and cap | fader and cap |
| MR1 | FX send | FX send | FX return |
| MR2 | `T` | `T` | empty |
| MR3 | gear | gear | gear |
| MR4 | `EQ` when supported | empty | `EQ` when supported |
| MR5 | `D` when supported | empty | `D` when supported |
| B1 | dB and collapse | dB and collapse | dB and collapse |
| B2 | full-width bottom bar | full-width bottom bar | empty |

A linked pair is one strip and shows two VU bars with a small gap.  A split
pair is two adjacent strips; each has one VU bar and its own fader.  The Control Room
output strips use the hardware-output layout; their stereo link is locked.
A unit without the FX bus, EQ or Dynamics draws the MR1/MR4/MR5 elements as
absent rather than as active controls.  The optional slots remain reserved
under the template rules; a per-device template may arrange the supported
elements differently, but it cannot add an unsupported element.

#### 2.8.7 Examples

Input, linked pair, UCX:

```text
┌──────────────────────────────────────┐
│                TC1 name              │  T1
│                TC2 pan               │  T2
│        TL3 [ M ]   [ S ] TR3         │  T3
│              -6.0          -6.0       │  M1
│  ML VU+labels │ MC fader │ MR1 FX send │  M2
│               │   + cap  │ MR2 T       │
│               │          │ MR3 gear    │
│               │          │ MR4 EQ      │
│               │          │ MR5 D       │
│            BC1 0.0       BR1 [-]      │  B1
│ BC2 [        Main         ▸ ]         │  B2
└──────────────────────────────────────┘
```

Software playback, linked pair, UCX:

```text
┌──────────────────────────────────────┐
│                TC1 name              │  T1
│                TC2 pan               │  T2
│        TL3 [ M ]   [ S ] TR3         │  T3
│              -6.0          -6.0       │  M1
│  ML VU+labels │ MC fader │ MR1 FX send │  M2
│               │   + cap  │ MR2 T       │
│               │          │ MR3 gear    │
│               │          │ MR4 empty   │
│               │          │ MR5 empty   │
│            BC1 0.0       BR1 [-]      │  B1
│ BC2 [        Main         ▸ ]         │  B2
└──────────────────────────────────────┘
```

Hardware output, linked pair, UCX:

```text
┌──────────────────────────────────────┐
│                TC1 name              │  T1
│              TC2 balance             │  T2
│        TL3 [ M ]   [ CUE ] TR3       │  T3
│              -6.0          -6.0       │  M1
│  ML VU+labels │ MC fader │ MR1 FX return │  M2
│               │   + cap  │ MR2 empty      │
│               │          │ MR3 gear      │
│               │          │ MR4 EQ        │
│               │          │ MR5 D         │
│            BC1 0.0       BR1 [-]      │  B1
│            (no B2)                    │
└──────────────────────────────────────┘
```

#### 2.8.8 Knobs

All strip and panel knobs use the same widget and print their value in the
knob face.  Drag vertically to turn, scroll over the knob to nudge, hold
Shift for fine movement and double-click to reset.  A linked input pair's
gain knob prints the left value above the right value; it remains one
control, so dragging or scrolling changes the left value and moves the right
value by the same delta.  Face values print at two point sizes before the
knob's font scale: 15 pt for a label of four characters or fewer, and one
uniform 13 pt for every longer label, one line or two, so values of
different lengths read at one size. The strip pan/balance knob prints
its readout one point below its tier. A unit knob (§2.1) keeps its
readout vertically centred on the disc centre like every knob and
prints its unit in the label style low inside the bottom of its
full disc — the black circle out to the outer edge of the rim
outline — under the value. The unit knobs are the Dynamics shared gain, attack
and release knobs (`dB`, `ms`, `ms`, §6) and the settings send FX
knob (`dB`, §4). No other knob carries a unit.

#### 2.8.9 Collapsed strip

The collapsed strip is a separate narrow layout: rotated name, `M`, `S` or
`CUE`, a VU element, a `+` expand button and a dark bottom display face.  It
does not use the T/M/B grid.  Collapsed state is per-GUI presentation.  It is
never synchronized between clients.  The face is short, spans the collapsed card
width, and uses the normal button face shape and colour; it carries no
control yet.  Its rows line up with the full strip's rows.  The `M`
button sits on the full strip's button row, at that row's height and
width.  The `S` or `CUE` button sits directly under it on the full
strip's numeric-readout row, at that row's height.  The VU element
starts at the same y as the full strip's fader canvas and has the
same height, so both meters share one scale and can be compared
visually.  The meter reuses the full strip's stereo VU column
and bar gap exactly, centred in the collapsed channel.  Level
stripes run outward on both sides of the bars, one per ruler
level, leaving the card's side inset (the guard) open.  Every
stripe has the same length on a mono channel and on a linked
pair.  Each stripe starts a little way out from its bar's outer
edge, leaving a small gap to the bar.
The bottom face has the height of the full strip's submix selector rect.
Collapsing and expanding animate the strip width.
During the animation the row occupies the tweened width.
During the animation the full strip's content is shown, clipped or revealed at the tweened right edge.
Every width tween lasts at least 160 ms.
A wider move keeps the fixed speed of one unit per millisecond.
It puts the `+` button on the B1 line.  The VU element keeps
the normal well colour: a linked pair shows two bars, a mono or split
channel shows one centred bar covering the level text, and the labels stay
centred in the element.

#### 2.8.10 Changing the layout

The layout is defined once, in `totalcontrol-layout`.  This table names the
place to change and what follows from it:

| Change | Where | Also update |
|---|---|---|
| row heights, content box, column positions | `LayoutMetrics` in `ui/totalcontrol/totalcontrol-layout/src/lib.rs` | the example document, the invariant tests |
| font sizes, knob, fader slot and cap dimensions | `VISUAL`, same file | the example document |
| colours | `ColorScheme::default()`, same file | the example document |
| which elements a template contains | `standard_elements`, same file | the template table in [`TOTALCONTROL-CHANNEL-TEMPLATE-SPEC.md`](TOTALCONTROL-CHANNEL-TEMPLATE-SPEC.md) |
| per-device layout overrides | the `devices` section of `gui-layout.json` | the device template rules in this section |
| a new element kind or placement | `ElementKind` and `ElementPlacement`, and `Grid::placement` | the schema enumerations, the template specification, the preview draw arm |
| a visual state such as hover, active or an open panel | the strip widgets, and `draw_card` in the preview | this section |
| the hand-drawn preview annotations | `totalcontrol-gui/src/bin/channel-preview.rs` | — |

After changing values:

```sh
cd ui/totalcontrol
cargo test -p totalcontrol-layout
cargo run -p totalcontrol-gui --bin channel-preview -- /tmp/layout.svg 2
cargo run -p totalcontrol-gui --bin channel-preview -- --example /tmp/gui-layout.json
python3 ../../scripts/check-docs.py
```

The second command renders the sheet for review.  The third writes an example
document plus its schema into a scratch directory; the checked-in
`docs/examples/gui-layout.json` carries the same values and keeps its
`../schema/gui-layout.schema.json` reference, because the schema lives in
`docs/schema`.  A checked-in example that differs from the compiled defaults
fails, as does a layout whose elements overlap, leave the card, leave the
content centre line, or whose tab and minimize faces no longer reach the card
edge.

The user document changes the same values at runtime for the preview.  It
does not change behaviour: the action of an element is bound to its kind in
code, not to the document.

#### 2.8.11 Layout preview

`channel-preview` renders a resolved layout to SVG: the template sheet, or one
strip with `--focus` and an element state.  It shares the geometry, the
element composition, the visual tokens and the semantic colour scheme with the
runtime, so a difference in geometry or composition is a defect.

| Reproduced | Approximated or absent |
|---|---|
| card and element rectangles, zoom scaling | font rasterisation, weights, anti-aliasing |
| element presence, placement and states | text metrics: the SVG baseline differs from the widget's box centring |
| tab and minimize faces, B2 bar | meter animation, peak hold, motion, hover timing |
| the semantic colours | slideout panel bodies: a labelled placeholder |
| each bar's meter well, colour zones and the level labels behind them | readouts and levels |

The preview reads no runtime state. Its sample names are factory names
reused from the UCX profile in `totalcontrol-core`, one representative
channel per template. The template sheet lays cards out as a mixer row:
neighbouring cards stand `geometry.strip_gap` apart, and the footer
states the gap and the content inset (`geometry.content_x`) it rendered.
Its scale range is `0.75..3.0`.
The runtime range is `0.375..3.0`.
Approve structure in the preview and pixels in the window.

## 3. Runtime reference

The device-service boundary, command queue, model snapshots and meter bus are
defined in [`TOTALCONTROL-ARCHITECTURE.md`](../TOTALCONTROL-ARCHITECTURE.md) §5
and §6. This specification only describes the visible result: a control shows
its local drag position immediately, and the next confirmed model snapshot
settles it.

The picker button shows the served unit's label at the top bar's text
size (§1.1), with its open/closed marker as a separate element beside
the name. It opens the standard menu card (§1.1); choosing an entry
closes the menu and requests the switch. The menu card's left edge
aligns with the picker's left edge, expanding right. The served unit
is not listed: the picker face already shows it, and no item is
shown twice (§1.1).
In TC client operation the remaining entries come from TCS: every other present unit plus the mock unit.
Selecting an entry requests a unit switch from TCS.
Every session closes at the switch. Every client reconnects on the new served unit.
The tray list shows present units only. It never shows the mock unit.

## 4. Settings panel

The panel follows the channel type.

The channel-control slideout's rows align, slot for slot, with the
channel strip's own rows. A slot is a centre the strip grid derives
from the layout document (`channel_slots` in `totalcontrol-layout`,
by the strip grid's formulas): the mute/solo buttons row, the fader
section top, the FX fader centre, the Trim, Settings (gear), EQ and
Dynamics tab centres, the level-readout row and the submix selector
row. A control a channel lacks leaves its slot empty, so a control
below never moves, and shared controls sit at the same height on
every channel. The panel is a stack of absolute layers over the full
strip height, at the strip's own coordinates: the card has no top
inset, so a row centred on a slot stands centred on the strip
element that defines the slot.  The one exception is `MS proc`: it
starts at the top of the Dynamics slot, aligned with the start of
the strip's `D` tab, the second slot from the bottom of the tab
stack.  The phase buttons stand centred on the level row, aligned
with the collapse button centred in its slot above the submix row.
A thin separator rule in the border colour stands one slideout row
gap (§2.5) below the buttons row on every panel, with at least that
gap again between the rule and the stack below it, setting the aligned
top zone off from the unaligned stack. On hardware outputs the talkback/loopback
group is the second exception: it is laid out from the panel bottom
upward (§4.2), under a second separator rule.

The `stereo` button stands at the slideout header height
(`slideouts.header_h`, the one button height of §2.5) at the header top (`slideouts.header_top`),
centred on the strip's title row, as on the other slideouts.
Every button and dropdown in the panel takes the front button height and font (§2.5).
Knobs take the full strip knob size (the pan knob's box, truncated
as in §4.4), not the smaller EQ/Dynamics slideout knob scale. The
send FX knob is a unit knob (§2.8.8): full disc with `dB` just
inside the bottom of the circle; its chain link takes the full knob
box height, so the row gap above `MS proc` stands under the disc.
Their face values print at the EQ knobs' point sizes (the slideout
knob scale), not at the full disc's. The
knobs above `MS proc` are laid out from the `MS proc` button
upward at the normal knob-row spaces: one standard row gap above
the button stands the send FX knob, and the width and gain knobs
step by one knob box plus the normal knob gap (the EQ panel's
pitch at this disc's scale), so the width stands one pitch above
send FX and the gain two pitches above it. The positions are
absolute chain links: a knob a channel does not show keeps its
space reserved, and every knob below stays put. The send FX knob
is not centred on the EQ tab slot. The AutoSet row stands one
row gap above the gain knob's box.

### 4.1 Input slideout slots

| Slot | Inputs 1/2 | Inputs 3/4 | Inputs 5-8 | Inputs 9+ |
|---|---|---|---|---|
| Header | `stereo` | `stereo` | `stereo` | `stereo` |
| Buttons (mute/solo row) | `+48V` | `instr.` + reference | reference | space |
| Above gain | `auto set` | `auto set` | space | space |
| Two knob pitches above send FX | gain knob | gain knob | space | space |
| One knob pitch above send FX | `width` | `width` | `width` | `width` |
| First knob above MS proc | `send FX` | `send FX` | `send FX` | `send FX` |
| Dynamics tab | `MS proc` | `MS proc` | `MS proc` | `MS proc` |
| Level readout | `Ø L` `Ø R` | `Ø L` `Ø R` | `Ø L` `Ø R` | `Ø L` `Ø R` |
| Submix selector | space | space | space | space |

### 4.2 Playback and output slideout slots

| Slot | Software playback | Hardware output |
|---|---|---|
| Header | `stereo` | `stereo` |
| Buttons (mute/solo row) | space | reference label above, reference dropdown |
| Fader top | space | `return FX` (top at the fader tops) |
| Settings (gear) tab | `width` (one knob pitch above send FX) | `Ø L` `Ø R` |
| First knob above MS proc | `send FX` | `no trim` |
| Dynamics tab | `MS proc` | space |
| Level readout | `Ø L` `Ø R` | space |
| Panel bottom group | space | `talkback` above `loopback` |

The Control Room output keeps its own reference group; `talkback`
is omitted on Control Room channels.

- 48 V and AutoSet are available on inputs 1/2; Inst and a gain knob
  on 3/4; a reference dropdown on 3-8; none from channel 9 on.
- The reference dropdown stands where the served backend offers a
  per-input Level Range list. Its entries are that list's names and
  codes, and its current entry is the channel's raw Level Range code.
  On UCX II and UC II the list on inputs 3-8 is `+13dBu`, `+19dBu`.
- The grouped 5-8 reference dropdown stands only on the UCX word
  pair, where no per-input list stands for those inputs. The
  reference levels for 5-8 then move together: any change to one
  applies to all four. Inputs 3 and 4 keep separate levels unless
  linked.
- Width is a pair control, -1.00 ... 1.00: 1.00 full stereo, 0.00
  mono and -1.00 swapped channels. It rewrites the pair's 2x2 send
  matrix in every routing that carries a live send; silent routings
  are untouched. Inputs and software playback share it. It is hidden
  on a mono input pair and on a split software-playback pair.
- MS Proc is a pair button on inputs and software playback. On the
  UCX it writes `NN05` on both input channels and rewrites the same
  2x2 send matrix with the M/S encoder (`L' = (L + R) / 2`,
  `R' = (L - R) / 2`); the UC writes the matrix only. Software
  playback rewrites the matrix only on both devices. It is hidden
  on a mono input pair and on a split software-playback pair.
- Software-playback phase is a pair of `Ø L` / `Ø R` buttons on the
  level row, like the input phase pair; a split playback pair shows
  a single `Ø`. Playback channels carry no phase register: the flag
  is host state and negates that source's send-matrix coefficients,
  including its FX send. Each side toggles independently.
- The `ref.` label is shown only when the reference dropdown below
  it is shown. It stands above the dropdown, centred over the
  dropdown alone. The UC has no per-channel reference control, so
  the UC input and output panels show neither.
- One control spans the panel content width; two controls share it
  with one gap, so their combined width equals a single control.
  `stereo`, `48V`, `autoset`, `no trim`, `loopback` and a phase pair
  therefore all end at the same right edge.
- Knobs keep one fixed column at the right: gain, width, send FX and
  return FX share a vertical centre line. `send`/`FX` and
  `return`/`FX` break over two lines to keep the label column narrow.
- Button labels and dropdown values are centred.
- A reference dropdown is the central picker (§1.1) at the slideout
  button height with a centred entry. It reserves the handle's width,
  so its label clips at the sides and the arrow stays visible.
- Input reference values are `-10 dBV`, `+4 dBu`, `Lo Gain`; output
  reference values are `-10 dBV`, `+4 dBu`, `Hi Gain`. Reference
  levels follow register groups: the three line-output pairs share
  one setting and the Phones/Main pair has its own.
- The talkback button is omitted on Control Room channels. It stands
  where the profile carries talkback receive, whether or not the
  unit carries the global talkback switch.
- The bottom group (`talkback`, `loopback`) is laid out from the panel
  bottom upward at the §2.5 minimum distance, `loopback` lowest with
  that distance as its guard from the panel edge; it does not stand on
  the level-readout slot. A separator rule stands just above the group
  on hardware outputs only, one separator gap (§2.5) over its top
  button.
- The Send FX knob mirrors the thin FX fader on the strip; the
  Return FX knob mirrors the thin fader on outputs. One value, two
  views.
- Every slideout fits the strip height at normal size: everything is
  visible at a glance and the panel does not scroll.
- The UCX has no PAD.

Control styles:

Buttons are only as wide as their label needs; list and menu rows are the
exception.

- `48V` uses the orange phantom outline.
- `STEREO`, `INST`, `AUTOSET`, `FX RETURN` and `LOOPBACK` use an orange
  text-and-outline engaged state.
- The Level button shows `-10dBV`, `+4dBu` or `LoGain` and cycles through the
  three values.
- Phase uses green text and a green outline when engaged.

### 3.1 Phase

Phase is available on every input channel at the bottom of the Settings
panel, and on hardware outputs.  The label is the symbol `Ø`, never the word:
a linked pair shows `Ø L` and `R Ø`, a single channel shows `Ø`.  Engaged
buttons use green text and a green outline.

### 3.2 Gain

Gain is a knob in the Settings panel for the four front inputs. Inputs 1/2
use the microphone range. Inputs 3/4 are the front instrument inputs with
their own preamp: 0.5 dB steps, 0–12 dB with Inst and the three-level
reference on the UCX, and 0–18 dB with PAD and Inst on the UC. They are
distinct from the line inputs 5–8. The knob writes the per-channel preamp
gain and follows the
stereo link. At connect the saved scene gain is written; a state word that
arrives before the scene is applied does not override it. On the UCX the knob
then follows physical encoder moves, which the unit reports in the IF1 state
stream.

A linked input pair uses the dual-readout gain knob defined in §3.2.1. An
unlinked input shows one value and the knob writes only that channel.

#### 3.2.1 Linked input gain knob

This element applies to every device model with input gain.

| Term | Form | Definition |
|---|---|---|
| left gain | gain value | The gain of the left input of the linked pair. |
| right gain | gain value | The gain of the right input of the linked pair. |
| higher gain | gain value | The greater of the left gain and the right gain. |
| knob position | gain value | The higher gain. |
| readout | two printed values | The left gain printed above the right gain. |
| readout wheel | wheel over one printed value | A knob step applied to one gain. |
| whole-knob gesture | drag or wheel outside a readout | A sequence of knob steps applied to both gains. |
| knob step | signed gain value | The change requested by one wheel notch or one drag update. |
| range limit | minimum or maximum | The lowest or highest value in the input's gain range. |

The linked input gain knob has two readouts. The left gain is printed above
the right gain. Both readouts remain visible at every value, including when
the gains are equal or both at a range limit.

The knob position is the higher gain. The angle, tick and value arc follow the
knob position. A change to the lower gain does not move them. When the lower
gain passes the higher gain, the knob position moves to the new higher gain.

A readout wheel applies its knob step to the gain under the pointer only. It
does not change the other gain. It remains available while the other gain is
at a range limit.

A whole-knob gesture applies one knob step to both gains. The gesture
continues only while the knob position is inside its range. The whole-knob
gesture stops when the knob position reaches a range limit.

A gain that reaches a range limit stops at that limit. The other gain
continues while the knob position stays inside its range. The offset between
the gains is preserved while both gains take the step. The offset changes when
one gain reaches a range limit before the other.

Double-click is a whole-knob gesture to the range minimum. Both gains reach
the minimum.

The pair remains linked during both gestures. The link state does not change.

The examples use a gain range of 0 to 65. The rules use the input's own gain
range.

| Starting left / right | Gesture | Resulting left / right | Knob position |
|---|---|---|---|
| 20 / 30 | readout wheel on left, +1 | 21 / 30 | 30 |
| 20 / 30 | readout wheel on right, +1 | 20 / 31 | 31 |
| 20 / 20 | readout wheel on right, +1 | 20 / 21 | 21 |
| 20 / 30 | whole-knob step, +1 | 21 / 31 | 31 |
| 30 / 20 | whole-knob step, +1 | 31 / 21 | 31 |
| 65 / 40 | readout wheel on right, +1 | 65 / 41 | 65 |
| 65 / 40 | whole-knob step, +1 | 65 / 40 | 65 |
| 0 / 10 | whole-knob step, -1 | 0 / 9 | 9 |
| 65 / 65 | whole-knob step, +1 | 65 / 65 | 65 |
| 20 / 30 | double-click | 0 / 0 | 0 |

#### 3.2.2 Open items

- RME indicator rule for unequal gains: verify whether the front-panel
  indicator follows the higher gain.
- RME range-limit behaviour: verify whether the front-panel control stops
  when the higher gain reaches a range limit.

### 3.3 Audio Configuration page

The rate, quantum and period authority model is in
[`TOTALCONTROL-AUDIO-PATH-SPEC.md`](TOTALCONTROL-AUDIO-PATH-SPEC.md). This
page presents that model; where the two differ, the audio-path specification
wins.

The device card at the top of the sidebar (or the gear on the folded rail)
opens the settings window (§16.10) on the Audio tab; the Options menu's
Audio Config entry opens the same tab. The device card's tooltip is `Audio
Config` while a device is connected and `Audio Config (only while a device is
connected)` otherwise. The tab needs a connected unit. The page is scrollable,
not a modal and not dimmed; `Escape` or a second press of the device card closes
the settings window.
The tab carries the Audio Configuration page in two columns separated
by a vertical rule. The left column holds DEVICE SETTINGS, GLOBAL and AUDIO
ENGINE. The right column holds DEVICE INFO and DIAGNOSTICS. The page starts
with the group the unit itself owns. Where
the unit has no readback, the saved scene value is written at connect and the
page shows that value. A value is written when it changes there.

| Row | UC | UCX |
|---|---|---|
| Clock source | yes | yes |
| Rate | yes | yes, when the device owns the rate |
| Actual rate | yes | yes |
| Line In reference | yes | — |
| Line Out reference | yes | — |
| Phones reference | yes | — |
| Optical | yes | yes |
| SPDIF | yes | yes |
| Single speed:<br>word clock | yes | yes |
| Word clock in<br>75 Ohm termination | later UC revision only | yes |
| EQ + D for record | — | yes |
| Pitch | yes | yes |
| Firmware | yes | yes |
| Serial | yes | yes |

Row presence derives from the served profile's capability flags.
The `Optical` row follows `optical_out`.
The `SPDIF` row follows `spdif_professional`.
The `Single speed word clock` row follows `word_clock_single_speed`.
The Line In, Line Out and Phones reference rows follow `global_line_refs`.
The termination row follows `word_clock_termination`, which is derived only
where a termination position is decoded (UC, UCX, UCX II, UC II, UFX II,
UFX III and UFX+).
On the UFX, Fireface 802, UCX II and UC II profiles the Optical,
SPDIF, single-speed, EQ + D for record, Pitch and reference rows
stand. On the Babyface Pro
FX profile the Optical, SPDIF, EQ + D for record and reference rows
stand; no single-speed row stands there.
On the Babyface-classic and Babyface Pro profiles the Optical,
SPDIF, EQ + D for record and Pitch rows stand; no single-speed,
reference or termination row stands there.
The `Input source` row follows `input_source` and stands on the UFX
(AES/ADAT2) and the Fireface 802 (XLR/Optical 2) profiles only.
The `Word clock output` row follows `word_clock_output` and stands on
the UCX II and UC II profiles only.
On the UFX II, UFX III and UFX+ profiles the SPDIF, single-speed and
termination rows stand; no Optical row stands there.
On the UFX, Fireface 802 and Babyface Pro FX profiles no termination row stands.
A served Fireface 802 FS unit is the exception: the `Optical 1` and
`Optical 2` rows follow `optical_out_fs`, which the packed backend
sets on a unit whose hardware revision is at least 200, and stand
in place of the single `Optical` row. `Optical 1` is a binary
dropdown (`ADAT`/`SPDIF`); `Optical 2` is a three-way dropdown
(`AES`/`ADAT`/`SPDIF`). The termination row stands on such a unit.

On/off options are checkboxes with their label, except the word-clock
termination checkbox, which stands after its caption. `Optical` and `SPDIF` are
dropdowns (`ADAT`/`SPDIF`, `Consumer`/`Professional`). Every caption and
control shares one left edge, and every dropdown has the same width.
Dropdown menus follow the shared menu law (§1.1, §16.11.1).

The options rows belong to the unit's own group. The UC offers five clock
sources, including LTC; the UCX offers four: Internal, SPDIF coax., Optical
and Word.

The `Clock source` row is a picker of the unit's own clock options only; it
never lists host engine modes. It is shown on every path. The picker is active
only while audio is stopped (no PCM owner and no host stream); while audio
runs it is a read-only report of the actual source. On a unit whose backend
cannot write the clock source (the profile `clock_writable` flag, device-profile
specification), the row is a read-only report at all times and its caption
states that clock source writes are not decoded for this unit yet.

DEVICE INFO lists only the digital inputs that carry a signal. The backend
reports the unit's digital inputs in the order of the unit's own settings
dialog rows. Each row shows `Lock` or `No lock` and the detected rate; the
rate is an em dash when the input is not locked. A row with no reported
input is absent. Rows appear and disappear as signals arrive, so the rows
below them move.

DEVICE INFO shows a `Hardware revision` row directly below Firmware
when the backend reports a hardware revision. The value is the
high word of the register `0x1c` reply as a plain decimal. The row is absent when
no word was reported.

The `Single speed word clock` row and the `Word clock in` row with its
`75 Ohm termination` label are clock-sync controls shown on every path
where the served profile derives their flags. The
label names the internal 75 Ohm resistor that terminates the word-clock
input. The signal-path settings (Optical and SPDIF format, the global
reference levels, EQ + D for record) and the Firmware/Serial readouts stay. The `Sample rate` row is the nominal-rate picker
with three states, derived from the detected audio path and the host stream:

| State | Condition | Presentation |
|---|---|---|
| Active | Internal clock, no conductor forces the rate, PipeWire owns the PCM or nobody does | an editable picker of the device-supported rates; sets `clock.rate` |
| Grayed | a conductor forces the rate, or another process owns the PCM (JACK or direct ALSA) | the actual rate as a grayed read-only value, no menu opens; tooltip names the owner |
| Filler | the clock source is external | a nonvisible placeholder of the same height |

In the Active state, selecting a rate sets the graph default `clock.rate` while
PipeWire owns the PCM, or writes the device clock server-free while idle (no
owner), with no sound server. PipeWire's own driver stream holding the PCM
open with no client playing and no forcing conductor does not gray the
picker: the picker sets the graph default while that stream is open.
A forcing conductor overrides the default: the picker is grayed then.
In the Grayed state the conductor sets the rate, so the picker reports
the device truth. Under a forcing PipeWire conductor the owner is the
conducting node; under JACK or direct ALSA it is the owning process. The
tooltip reads `Controlled by <owner>`. A grayed control never shows an
"applying…" state. The `Current rate` row directly below is a read-only readout
of the device's actual clock, shown in every state: the nominal rate with pitch
applied when pitch is active, and the stream/graph rate otherwise. It is
displayed in hertz with a thousands separator (e.g. `47,952 Hz`), so the
displayed value is the truth even when pitch detunes the clock. Each row keeps
one vertical slot whether it is a picker, a readout or a placeholder, so the
card does not resize between states (§4). The engine group names the current
rate authority.
Read-only reports (the current rate, Graph and the latency readout) use the
secondary text colour; editable controls use the primary colour; a grayed
owner-controlled value uses the disabled text colour.

Pitch is a -5.0 % … +5.0 % slider at the end of the device controls, directly
above the Firmware readout. Drag and wheel
move in 0.1 % steps. The pitch slider has no Shift fine mode (0.1 % is already
fine enough). Double-click resets to 0.0 %. Every change is stored immediately
and written to the device clock at once. While the IRQ policy is still being
applied after a rate or quantum change, the clock write waits for the
re-prepare confirmation; the stored value and the slider update immediately.
The positive end follows the pitch envelope: the transport carries the
programmed clock only up to the band's packet capacity (DRIVER-DESIGN
§4.1.1), so at 192 kHz the slider ends at +4.1 %; every other rate offers the
full +5.0 %. A saved pitch above the running rate's envelope clamps to the
slider maximum when the rate changes.
Pitch is a device-clock control, so it behaves the same on every audio path:
the slider is shown when `Clock source` is Internal. Under an external clock
source (SPDIF, Optical/ADAT, Word Clock) the unit is slaved: the slider is
shown disabled at 0 % with a tooltip, pitch is held at 0 % and the externally
applied rate is respected.
A conducting PipeWire client sets the nominal graph rate; the device clock
carries the pitch and the host stream follows the detuned clock. When a client
changes the rate, TotalControl re-applies the pitch after the change, clamped
to the new rate's envelope.

Pitch starts from a clean slate (0 %). It is reset to 0 on a clock-source
change, at startup and on a scene load. A saved pitch is not auto-restored to the clock; the user sets
pitch from the slider after the transition.

The panel is 360 px wide at scale 1 and its caption column is 110 px. The
width reserves the thin scrollbar's width so an appearing scrollbar does not
overlay the content's right edge. The card is as tall as its content; its
scroll area fills to the window-height cap, so dropdown menus have room below
the last rows. Longer labels wrap rather than widening the column;
`Single speed:` sits above `word clock`.

On the UCX the options word, the reference levels and the 48 V/Inst/Level
switches have no readback. The saved scene value is written at connect and the
sheet shows that value. Input gain is also written from the saved scene at
connect; the Gain knob follows later encoder moves.

The UC reference rows are the unit's global options word. The UCX handles
input and output sensitivity per channel instead, in per-channel registers
(`NN08` on inputs 3/4, `0x0407`–`0x0707` for inputs 5–8, `NN08` on the output
pairs, `0x1808/0x1908` for Phones). Where one control drives a group, it
writes each channel's own register. Rows a unit has no register for are absent
rather than shown inert.

Below the device group, the host engine group shows the rate, quantum and
latency. The device clock is the hub. While a stream runs, the group renders
from kernel facts even when PipeWire is not running: the heading names the
owner (`AUDIO ENGINE · Bitwig Studio`, `JACK` or `ALSA`), the rate and quantum
are grayed read-only reports, and `Graph` is the running rate. The "PipeWire
is not running" notice is shown only when there is no stream and no graph.

`Quantum` is the host buffer: the graph period and, under interrupt
scheduling, the ALSA period. The engine always uses interrupt scheduling with
the period-aligned cushion `H = 2·P`; there is no playback-mode control. A
larger quantum is the smooth-playback choice: it raises the period, the
cushion and the queued audio, at the cost of latency.

The `Input` row precedes the `Output` row. It shows `—` until the capture
chain is measured. The `Output` row carries the tooltip "Output latency (host
to analog output)". It is a fixed block: the first line is the total (`x.x
ms`), and the formula (USB queue, device lead, converter, host term) wraps
below. The host term is the live `snd_pcm_delay` of the running stream, split
into the ring fill and the in-flight queue; while idle it is the graph
quantum. The label names the authority: `graph` on the PipeWire and JACK
paths, `ring` on direct ALSA. The formula and the calibration basis are in the
manual §14. Both rows keep their height in every state.

The group also shows the Fireface sink's host volume in percent and dB, with a
`0 dB` action. The host volume is an attenuation before the interface, so it
lowers the playback meters by the same amount; the interface's own faders
remain the monitoring level.

The engine group always shows `Graph`, the graph rate: the running PCM rate
while a stream plays, else the graph default. A forcing conductor sets the
rate; otherwise the rate picker sets the graph default and the server-free
idle write sets the device rate. PipeWire's own driver stream holding the
PCM open, with no client playing and no forcing conductor, does not gray
either picker. When
another process owns the PCM — `jackd` or a DAW opening the card directly —
the heading names the owner and the pickers are grayed read-only reports. The
quantum picker is active whenever no conductor forces the quantum and the
path is not an external owner. A
running stream without a quantum conductor still allows a value change: TCS
writes the default and asks the graph to re-prepare. Under a conductor or a
source with its own quantum the picker stores a pending default and reports
the running value. The clock-source picker is active only while audio is
stopped (no PCM owner and no stream); while audio runs it reports the actual
source read-only.

The quantum picker offers only driver-valid values at or above the pitch-safe
minimum. On the interrupt transport it offers only whole multiples of the
period floor. On ISO the floor is the driver's `iso_packets` URB: a shorter
URB lowers the floor and the buffer minimum, and the picker follows the
reported envelope. The pitch-safe minimum (96/192/384 frames at 48/96/192 kHz)
is the default when no quantum is stored. A selected value below the
pitch-safe minimum while pitch is active shows "Pitch needs N+ samples at this
rate; raise the quantum." A value below the stability minimum shows "Audio
stream can stutter below N samples." and is not offered. A rate change raises a
quantum below the new pitch-safe minimum and reports it. While a conductor or a
source quantum owns the value, the picker keeps the pending default and the
running `Period` row carries the owner's value; a notice names the owner.

On the JACK / direct-ALSA path the owner adopts a rate and the device follows
it; TotalControl reports the device truth and reapplies the scene on a rate
change. Under JACK the server's `-p`/`-n` are the driver period and buffer; the
same whole-URB and buffer-minimum rules apply, and the picker reports the
running period. When an owner takes the PCM, TotalControl releases any global force it
wrote so the owner's rate and quantum apply. While an owner holds the PCM a
rate or quantum request through OSC is reported as controlled by the owner,
never applied and never shown as "applying…". On release, TotalControl
re-applies the policy and the picker bounds with the adopted values and
reapplies the scene; it does not restore an older rate or quantum.

Under an external clock the device rate is the authority. TotalControl writes
that rate as the preferred graph default, never as a force. A host that runs
another rate produces a persistent mismatch line; setting the host rate is the
user's responsibility. The clock source is writable only while audio is
stopped.

While a conductor forces the rate or the quantum, that conductor is the
authority. The corresponding picker is a grayed report and no pending
state is shown for that value. PipeWire's own idle driver stream is not
an authority. A rate or quantum
change made while no stream runs applies asynchronously. While the desired
default differs from the running value the panel shows one pending state per
value, by colour only: the Graph
row shows the actual rate in orange, the **selected value inside the quantum
listbox** is orange while the running graph quantum differs from the request,
and the device-rate picker compares its readback to the selection. There is no
separate "applying…" message and no separate actual-value readout; the value
being confirmed is itself the indicator. A bottom-centre toast announces the
change at the moment it is requested. When the actual matches the desired the
value returns to its normal colour.

The quantum confirmation reads the running graph quantum and the PCM period.
The scheduling policy pins `api.alsa.period-size` to the selected quantum on
both Pro Audio nodes: the ALSA node retains its last negotiated period as a
node property and would otherwise override the graph quantum. Under interrupt
scheduling the PCM period must equal the pinned quantum on both directions. A
PCM period that differs from the graph quantum is a fault: the panel reports
the running PCM period and the policy is reapplied. The picker offers the
driver's period floor intersected
with the host policy bounds (`clock.min-quantum`/`max-quantum`). On the
interrupt transport it offers only whole multiples of the period floor; on
ISO it offers every value at or above the floor.
While no stream runs, TotalControl is the authority for the quantum: the
selection is written as `clock.quantum`, a refused request is retried once, and
a value the host still does not run is replaced by the actual value on the next
poll with a bottom-centre notice. An idle apply pins the period before and
after its capture re-prepare and confirms both directions before the value is
shown as applied. While a stream runs the stream's quantum wins and the picker
is a grayed report; TotalControl does not write a global force under the
stream, and the policy props land at the next natural re-prepare. The device
rate is verified by reading
the unit's state word (`0x11`) and comparing its rate index to the set rate
(UC spec §9.1, UCX spec §11.7). The readback polls the rate value at 50 ms
while pending; the rate index matching the selection is the confirmation.
The selected rate stays the desired value until the user selects another.
If the device does not reach the selected rate within three seconds while a
stream is open, a toast reports the rate the device is still at.

The host stream is the rate authority on every path. TotalControl writes the
graph defaults `clock.rate` / `clock.quantum`; a client that sets
`node.force-rate` / `node.force-quantum` (or uses the JACK API) overrides them,
and TotalControl follows it. TotalControl never re-asserts a global
`clock.force-rate` while a stream runs: the global force clears the client's
node lock in the PipeWire graph. The client's node is the owner; its name is
shown in the heading and the picker tooltips. When the stream stops, the device
keeps the last rate and quantum; the next start uses the last value.
The scheduling policy pins `api.alsa.period-size` to the running graph quantum
and sizes the cushion `H = 2·P` from that running value, not from a stored
target. A client that changes its own quantum is followed; the pin and the
cushion are updated at the next re-prepare.
A DAW that uses the JACK API or the node force/lock properties conducts the
graph. A stream that only follows the graph runs at the graph's current rate;
a second stream at another rate is resampled into it, because the device has
one clock.
Slaved to an external clock, the device is the authority: the rate picker is a
grayed report, a stream must match the external rate, and a conflicting client
request is refused and reported. TotalControl writes the device's rate as the
preferred graph default, never as a force. The external-source field decode
follows the spec layout and is not yet hardware-verified (UC spec §9.1 open
item).

The installer's PipeWire clock policy (`99-fireface.conf`) sets
`clock.allowed-rates` to the nine rates every supported device runs (32–192
kHz); the driver rejects any rate above the device's cap, so the graph never
selects a rate the device cannot run. At connect TotalControl applies the
connected device's envelope to `clock.allowed-rates`, keeping the previous
value; with the installed policy this is already correct, so a PipeWire restart
keeps the right list. On disconnect or a clean exit it restores the previous
value if the list is still the one it wrote. A clean exit releases a global
override it wrote; the graph defaults keep the last value.

`Diagnostics` lists the kernel transport error counters in three sections
by reset behaviour, each with a header whose tooltip states that behaviour.
Headers grow quieter as their level deepens and use the secondary label colour
(white is reserved for user-editable values): `Diagnostics` is a level-2 header
in small caps like the level-1 `DEVICE` / `AUDIO ENGINE` headers but at normal
text size and without a rule; `Scheduling`, `This stream` and `Session` are
level-3 headers in italic, without underline.

`reset` clears the cumulative and per-run counted rows. Counting runs on every
tick, independent of whether the drawer is open.

- **Scheduling** — `underrun / overrun` (host ring) and `errors`
  (device-requested stream restarts after output-error status frames /
  output-error notice frames with no restart). Cumulative, cleared only
  by `reset`; never cleared by a stream restart. The metric for tuning
  quantum and host load.
- **This stream** — `max stall` (the longest host write stall), `usb` (packet
  status errors), `bad packets` (short, malformed, misaligned or dropped) and
  `feedback` (clock-tracking packet detail). Per-run: cleared when the stream
  restarts (a rate or quantum change, or a recovery), not by player
  start/stop (§13). The startup and rate-switch packet burst is excluded by
  the per-run reset.
  `max stall` is measured after the startup mute window. It shows `—` while no
  stream runs. It turns red when it exceeds the current
  stream's playable ring cushion, `(buffer − period)` frames at the stream's
  rate, and stays gray otherwise. The cushion comes from that stream's own
  period and buffer, never from an earlier stream.
- **Session** — `recover` (engine restarts), `gaps` (missing packets),
  `rate mismatch` (sustained cadence disagreement), `pointer` (driver/core
  pointer divergence) and `events dropped` (hwdep event overflow).
  Cumulative, cleared only by `reset`.

`underrun / overrun`, `gaps` and `bad packets` show `in / out`;
`errors` shows restarts / notices; the rest are totals. `in` is device-to-host (capture), `out` is host-to-device
(playback); the host is the computer. A non-zero error row is red;
`max stall` is red only when it exceeds the current stream's playable
cushion. Row labels
are plain; each row and header carries a tooltip with its meaning and
reset class. The manual carries the full meaning and mitigation. The
section is absent when the backend does not expose counters.

## 5. Equalizer panel

EQ and low cut are available on every hardware input and every hardware
output. The EQ trigger appears on both rows; playback strips have no EQ.

### 4.1 Response plot

<- The plot spans the full panel width, edge to edge. The vertical scale
  (`+24`, `0`, `-24`) is drawn inside the plot's left border, raised
  off its grid lines.
- Frequency readings are drawn only at interior positions (`100`,
  `1k`, `10k`), set below the plot's bottom edge. The readings at the
  very edges (20 Hz, 20 kHz) are not drawn: centred on the border
  they would be cut off.
- The response line is drawn in segments: red low, green mid, blue
  high. While the low cut is on, the part below the low-cut cutoff
  frequency is orange (`PHANTOM`, independent of the EQ bypass), the
  low cut's own segment, as in TotalMix FX. While the low cut is off,
  no orange segment is drawn.
- No vertical dotted or dashed line is drawn at the low-cut
  frequency, in either state. The low-cut hit area stays at the
  plot's bottom edge.
- The boundaries are `sqrt(f1*f2)` and `sqrt(f2*f3)`, where the three band
  frequencies are sorted.
- The three band frequencies are always present, including when a band is off.
- Each band's frequency is marked on the plot: a thin dotted vertical
  line at its centre frequency, starting under the band number
  (`1`, `2`, `3`) at the plot top with a gap between the number and
  the line, in the strip-button text size (`TEXT_STRIP_BUTTON`).
  Drawn for every band, Off included, in the band colour under the
  one muting law (further dimmed for an Off band).
- No numerical readout stands inside the plot while a handle is dragged.
  The scale numbers, the band numbers and the frequency readings stay.
- Every knob in a band's stack carries that stack's band colour on its arc:
  the gain, frequency and Q knobs alike.
- A band handle is an unfilled circle carrying no number: the band
  numbers stand at the plot top. The response line stays visible
  through the circle while the band is grabbed.
- One muting law governs the whole panel: while a section is off,
  every control that belongs to that section desaturates, and while
  it is on, every one of them is bright — no control of an off
  section stays lit, and no control of an on section dims. The
  section's own state governs: the EQ bypass mutes the bands, and
  the low cut's state mutes the low-cut row, independently of the
  bypass. The low cut works independently of the EQ: it stays
  heard and editable while the EQ is bypassed, and its knob ring
  and readout follow the low cut's own state alone.
- While the EQ is bypassed, every band colour in the panel is muted: the
  response line, the band shapes, the handles, the knob arcs and the type
  buttons. Every band knob readout — gain, frequency and Q alike —
  desaturates with them. Bright while enabled.
- The low cut's colour is the standard orange (`PHANTOM`): its
  button lights in the stereo button's manner while enabled: an
  orange outline and orange label on the dark face, with no filled
  face — its knob arc carries the orange too. While the low cut itself is off, the same law
  applies to its row: the knob arc and readout desaturate, the
  graph line and handle mute, and the selected slope button grays
  to the muted orange (the unselected slope buttons are unchanged,
  as inactive buttons take no colour). The slope buttons' text
  keeps its unlit styling in every state.
- One refinement of wording, not of the law: type-button and
  type-dropdown text mutes one step gentler than fills and arcs, so
  the words stay readable. Readouts mute fully, like arcs.
- The plotted response is cut off at the plot's ±24 dB boundaries: a
  curve crossing a boundary ends at the interpolated crossing point
  and resumes where it re-enters. It is never drawn flat along the
  boundary.
- The plotted response is the sum of the bands' RBJ biquad responses in dB
  at the current sample rate, plus the low cut. Bell and both shelves use
  `alpha = sin(w0) / (2Q)` with the band's own Q, so a shelf reaches its
  gain on its plateau and half its gain at its centre frequency, and Q
  changes the transition width. The low-pass band is an RBJ low pass.
  The low cut is a Butterworth high-pass of order `slope / 6`.

### 4.2 Bands

| Parameter | Range |
|---|---|
| Gain | ±20 dB |
| Frequency | 20 Hz..20 kHz |
| Q | 0.7..5.0; 0.4..9.9 on wide-generation units (listed products at or above their version thresholds, `presets.rs::eq_q_range`) |

Band 1 is Bell or Low Shelf. Band 2 is Bell. Band 3 is Bell, High
Shelf or Low Pass. These are the band's register types
(`EqBandType::for_band`), the same list every per-band type setter
accepts on every backend that has EQ.

The UI model uses Hz and Q × 10. That mapping is written to the device.

#### Type selection

A type button shows the band number and a short type label (`1 Low`,
`2 Bell`, `3 High`, `3 LP`). Pressing it never changes the filter
immediately. It opens a dropdown under the button listing the
band's other types: every register type except the one the button
already shows, each member once. The
dropdown is an overlay layer over the knobs below it; it does not push
any row down. Selecting one writes that type and closes the dropdown. A band whose
only selectable member is the one the button already shows — band 2
as Bell — has no dropdown, and pressing its button does nothing: a
list whose single member is already on the button would show that
member twice.

Dropdown names are the RME register names: Bell, Low Shelf,
High Shelf, Low Pass (FIREFFACE-UCX-PROTOCOL-SPEC §8.1,
TOTALCONTROL-OSC-SPEC §7.2). There is no Off type: the registers
carry no such value, so no list offers it and no per-band write
accepts it. The selector lists are the same on every backend that
has EQ and on every product: band 1 Bell and Low Shelf, band 3
Bell, High Shelf and Low Pass. A band must already have ended
its filter to stop its effect: a Bell or Shelf at 0 dB is flat, and
a Low Pass band stops filtering by changing type (the channel EQ
enable, `NN40`, still gates all three bands together).

#### Hamburger menu

Stack 4 of row 1 carries a hamburger button. It opens a standard
anchored menu. The main card's left edge aligns with the hamburger
button's left edge and the card expands right over the neighbouring
strips. Near the row's right edge the menu flips: the main card's
right edge aligns with the hamburger's right edge and expands left.
The menu follows the Options menu construction: ghost items with left
labels at zero spacing in a dialog card, at the font setting's size
(§1.1). Items
are the TotalMix FX preset menu in order: Recall, Save, Import,
Export, Factory, Reset, Rename. A press outside the cards closes the
menu.

In the mixer rows the cards float as a window-level overlay
anchored at the hamburger; in the Quick view they float as a
block-level overlay. No row moves, no slideout row moves, and the
EQ slideout with its menu is the same in both views. In the
Control Room there is no overlay host (the section is pinned to
the window's right edge); the cards draw as layers over the panel
inside its own allocation, under row 1. Every host places the
cards by the one menu law: the main card's left edge at the
hamburger's left edge, expanding right, the submenu beside it;
at its visible right bound — the window's, the block's or the
panel's — the pair flips left. No host widens its allocation
for the menu (§1.1).

A submenu flies out to the right of the main card, its first item
level with its parent item, which stays highlighted; the main menu
stays visible and is never covered. Near the right edge the submenu
flies out to the main card's left instead. The preset slot lists
(Recall, Save, Factory, Rename) render compact — absolute line
height and tight vertical padding — so all sixteen slots fit
vertically inside the panel height without scrolling. The list
shifts up from its level position only as far as the bound that
paints it requires (the panel's bottom guard in a panel-bounded
host, the window's bottom edge for the mixer-row overlay), and
scrolls only when the list alone is taller than that bound (§1.1). Recall, Save and Rename list the
served preset names — the default `EQ Preset N` label where a slot has
none — sixteen slots on every current profile. Factory lists the fourteen factory preset names from the
TotalMix FX factory name table, in table order, on every profile. Selecting a Rename entry opens a small rename dialog (one text
field, OK and Cancel): the trimmed name, empty restoring the
slot's default label, is written to the server's EQ preset name
table, so every client renames together. The slot list scrolls
inside the panel height. Selecting a slot recalls, stores or
applies that preset through the server's preset actions
(`preset_recall`, `preset_store`, `preset_factory`, EQ family 0),
and closes the menu. Hovering a parent item opens its submenu;
hovering another main item closes it again. Pressing a parent
item keeps its submenu open.

Reset flattens all three band gains to 0 dB and bypasses the EQ.
Frequencies, types, Q and the low cut are untouched.

Import and Export use the standard file dialogs and the shared
effect-preset file format below. Import validates the whole file
before applying anything; a file with a wrong format tag, version,
family, an unavailable band type or an invalid low-cut slope changes
nothing. Applying writes through the same setters and OSC
notifications as the slideout controls, clamped to the slideout
ranges, types first and the EQ enable last.

#### Effect-preset file format

One JSON document per preset file, shared by every effect family
that carries a preset menu. Each preset type has its own standard
file extension: EQ `.tceq`, Dynamics `.tcdyn`, FX `.tcfx` (the reverb
and echo families share `.tcfx`; the `family` field inside still
names the family). The import and export dialogs filter on the
type's extension.

| Field | Type | Meaning |
|---|---|---|
| `format` | string | Always `"totalcontrol.effect-preset"`. |
| `version` | number | Format version. Currently `1`. |
| `family` | string | The effect family: `"eq"`, `"dynamics"`, `"reverb"`, `"echo"`. |
| `name` | string | The preset's name (the export file's stem). |
| `parameters` | object | The family's own state struct, serialized as-is. |

For `family: "eq"`, `parameters` is the EQ state: `enabled`, three
`bands` (each `band_type` — `Off`, `Bell`, `LowShelf`, `HighShelf`,
`LowPass` — `freq_hz`, `q`, `gain_db`), `low_cut_freq_hz`,
`low_cut_slope_db_oct` and `low_cut_enabled`. The Dynamics and FX
families carry their own state structs in the same field when their
menus land (H8); the envelope does not change.

### 4.3 Low cut

The low-cut row follows the same four stacks:

- the two-line `low`/`cut` on/off button in the label stack;
- the frequency knob in stack 2;
- the slope choice across stacks 3 and 4, two slopes per stack
  (6 and 12 in stack 3, 18 and 24 in stack 4, in dB/oct).

On a device without a low cut, the label stack shows the inert two-line
`low`/`cut` label instead of the button. Low cut is independent of
the main EQ bypass. Frequency and slope remain editable while it is off, and
the plotted low-cut response is omitted while off.

### 4.4 Panel geometry

Inline slideouts keep at least 8 px between the panel edge and content
(`theme::FLYOUT_PAD`). This applies to Settings, EQ, Dynamics and Trim.

The EQ and Dynamics slideouts share one grid definition, used for
every hardware input and every hardware output: a label stack plus
three knob stacks. The grid is defined once in the layout document
(`slideouts` in `gui-layout.json`, `totalcontrol-layout`); the
`strip.rs` constants are its compiled defaults. The panel width is
derived from the grid — guard padding, the label stack, three knob
stacks and the guards between them — with no hand-set slack. Both
panels are this wide and exactly the strip height; each plot takes
the height the grid leaves over. The guard
between stacks is the panel guard width (`FLYOUT_PAD`). Every row
except row 2 sits inside the guard padding. Row 2, the response plot,
spans the full panel width edge to edge. Row 1's EQ button sits in
the label stack and overflows into stack 2; the hamburger button
sits in stack 4. The EQ button hugs its label (§4.5): it is as
wide as `EQ` plus its padding and nothing more. The hamburger is
a unique element with its own size, a little wider than the
header height (`EQ_HAM_W` = 1.3 × `EQ_HEADER_H`); it does not
take the EQ button's width. Row 1's labels use the channel strip nameplate's
text size — the one definition (`TEXT_STRIP_NAME`) the strip name
uses — at the default line height in button faces one line-height
tall (`EQ_HEADER_H` = 1.3 × `TITLE_H`), the row centred on the
strip title row by its top inset (`EQ_TOP` = `TITLE_TOP` shifted
up by half the overflow), with the strip header's own text
construction, so the glyphs centre on their faces and row 1's
baseline sits at the same distance from the panel top as the
channel name's does from the strip top. This title geometry is
the one definition for the channel strip and every slideout
beside it (Settings, Trim, Dynamics, EQ): each slideout card's
top inset is the title top (EQ: `EQ_TOP`), and each slideout's
first row is centred on the title row, so text labels at row 1 of
the strip and of every slideout always align. No
state word stands beside the EQ button: its lit face shows the
state. Band rows carry two-line labels in the label
stack (`gain` over `dB`, `freq` over `Hz`). The EQ panel has no
tooltips.

In the EQ plot, the frequency readings stand inside the plot's
bottom edge, the `BYPASS` word inside its top-right corner, and the
band numbers stand slightly into the plot's top margin, above its
top edge.

Every slideout graph's graphical area takes the one central plot
style: the `plot_style` section of the layout document
(`gui-layout.json`, resolved in the GUI as `theme::PlotStyle`),
holding the background, grid and reference colours, the label
colour and size, the grid and curve widths, the top margin and
the desaturated (section-off) alpha. The same values style the
EQ plot, the Dynamics graph (§6) and any future slideout plot, and
the document governs them: no plot styles its own graphical area.
The layout document is the theming surface of the mixer; a plot
style saved there applies to every graphical area at once.

The panel is exactly the standard strip height (360 px at scale 1,
`STRIP_H`). The top inset is the header top (`EQ_TOP`), the
bottom guard is `FLYOUT_PAD`, the six inter-row gaps, the
header row (`EQ_HEADER_H`) and type row (`EQ_TYPE_ROW_H`, their
natural heights), and the four knob rows fit inside it; the plot
height is solved from the remainder, so the panel fits its fixed
height exactly and the bottom guard stays inside the panel.
The Dynamics panel has no bottom guard: its Auto Level band
runs to the panel bottom (§6). The
plot stands close in the grid: the header-to-plot gap
(`plot_top_gap`) is its own grid constant, tighter than the
standard row gap. The gap below the plot (`plot_gap`, plot to
the first row under it) is the standard slideout row gap, in the
Dynamics panel exactly as in the EQ panel (one rule, §6): the
type selector buttons in the EQ panel keep at least the minimum
button distance (§2.5) from the plot over them. Successive knob rows
(gain, freq, Q, low cut) step by one full knob box:
the gap between successive truncated knob boxes is the truncated
segment (`knob_gap`, 5.54 px at the defaults). The panel lays
out upward from its bottom knob rows at that pitch. The
type-to-gain gap is its own grid constant (`type_gap`): the type
row's centre stands 32.5 px over the gain row's centre at the
defaults. The plot takes the height that remains over the type
row. The low-cut frequency knob is a unit knob: its readout
carries the unit `Hz` inside the disc, and no label row stands
under it. Its full disc stands one truncated segment taller than
a truncated knob box, funded by the plot height, so the plot and
the segment together keep the panel at its fixed height.

The type dropdown and the hamburger menu are overlay layers over the
knob rows, anchored under the button that opened them from the row
heights. Opening either moves no row. Opening one closes the other.

The EQ panel carries no scrollable wrapper at all: its grid fits
its fixed height exactly, so there is nothing to scroll, at any
zoom. No slideout shows a scrollbar at normal size.

### 4.5 Slideout sections and grid

A slideout panel is a set of **sections**: each section is a group
of rows governed by one enable. The EQ slideout's EQ section is
the response plot, the type row and the three band knob rows
(gain, freq, Q) under it; the low-cut row is its own section under
the low-cut enable. The Dynamics slideout follows the same shape:
the Dynamics section (plot, shared row, compressor and expander
rows) stands under the `DYN` enable, and the Auto Level row is its
own section under the independent `auto`/`level` enable, so the
Auto Level knobs desaturate on their own switch, not on `DYN`.

| Term | Definition |
|---|---|
| Section | The rows of a slideout governed by one enable switch. |
| Enable button | The section's switch in the panel header. It hugs its label: as wide as its text plus its padding, never a column width. |
| Knob stack | One column of the grid: a knob centred in a fixed stack width, with its readout. |

The laws, for every slideout:

- **One enable per section.** Everything in a section — its
  indicator or plot, its type selectors, its knobs and their
  readouts — takes that section's bright or dim state and no
  other's. The EQ section is governed by the EQ enable alone;
  the low-cut row by the low-cut enable alone, independent of
  the EQ bypass.
- **Enable buttons hug their label.** An enable button (EQ here,
  Dynamics functions later) is exactly as wide as its text plus
  its padding. A button that is its own element — the hamburger
  — carries its own size instead of a neighbour's.
- **Knob rows step by one full knob box.** Within a section,
  successive knob rows stand one knob box pitch apart
  vertically: the gap between the truncated knob boxes is the
  truncated segment (`knob_gap` at the defaults). The knob
  stacks stand one knob box plus the guard apart horizontally.
  Where a fixed panel height binds — the EQ panel is exactly
  the strip height — the plot takes the height the grid leaves
  over. The horizontal pitch never changes to pay for it, so
  columns never break.
- **Rows outside a section align to the section's columns.** A
  row belonging to another section (the low-cut row under the EQ
  section) keeps its knobs in the section's knob stacks, so every
  knob in every row shares the same column edges.
- **A secondary section stands on its own band.** The low-cut row
  and the Auto Level row each stand edge to edge on the section
  band: the panel surface lifted one step, the lighter tone the
  Reverb panel's tail band takes against its controls band. The
  band changes no row height or position. The Dynamics panel
  carries three bands (§6): the shared row on the lighter band at
  the top, the compressor and expander rows on the standard
  panel surface between them, and the Auto Level row on the
  lighter band at the bottom, running to the panel bottom.
- **Dropdowns list the selectable set.** A type or mode dropdown
  lists every member the control can take, each member once. The EQ
  type dropdown omits the member the button already shows (§4.2);
  other dropdowns include the current member and mark it selected.
  A control whose only selectable member is the one it already
  shows opens no dropdown.

A slideout has no close button; the strip tab that opened it closes it again.
When vertical space is tight, a knob label may sit over the unused bottom
margin of its knob, with the panel background behind the label.

## 6. Dynamics panel

A **D** tab opens on every hardware input and every hardware output. Playback
strips have no Dynamics.

| Row | Controls |
|---|---|
| Header | `DYN` enable button at the left (hugging its label, like `EQ`), hamburger menu button in the fourth stack |
| Plot | The amplitude graph, full panel width |
| Shared | Gain −30..+30 dB, Attack 0..200 ms, Release 100..999 ms, each with its standard label under the knob, at the same distance from the knob as the Auto Level labels; the three are unit knobs (§2.8.8): full disc, `dB`/`ms`/`ms` just inside the bottom of the circle. The row stands on the lighter section band edge to edge |
| Section | `compressor` heading over the compressor column, `expander` heading over the expander column (standard text colour), standing close over the threshold knobs: a label-height row ending a tight gap above them |
| Threshold | Compressor −60..0 dB (red arc), expander −99..−20 dB (green arc); row label `threshold` over `dB` in the label stack |
| Ratio | Compressor 1..10 (red arc), expander 1..10 (green arc); row label `ratio` in the label stack |
| Auto Level | Two-line `auto`/`level` button in the label stack, max gain 0..18 dB, headroom 3..12 dB, rise 0.1..9.9 s, each knob with its standard label under it. The lighter band runs to the panel bottom, with no bottom guard under it: the knobs stand at the EQ low-cut knob's height, and their labels in the strip's bottom band, level with the submix selector |

Gain, attack and release are shared between compressor and expander.

The panel follows the host application's layout: the amplitude graph spans the
top, the shared Gain/Attack/Release knobs sit below it, then the
Compressor/Expander columns and the Auto Level row. Compressor aligns with
Attack and Expander with Release. Threshold and ratio are grouped as one
tightly spaced block to show that they belong together; the ratio row is
labelled `ratio` in the label stack. The panel is built on the shared
slideout grid (§4.4, §4.5) at the EQ panel's width and height, with no
scrolling; the plot takes the height the grid leaves over, so it is as
high as the panel budget allows. Three bands carry the rows: the shared
row on the lighter band at the top, compressor and expander on the
standard panel surface, and Auto Level on the lighter band at the
bottom, running to the panel bottom. The headings stand close over
the threshold knobs and the Auto Level band has no bottom guard
under it, so the height freed goes to the plot. Every knob label
stands the same distance under its knob, shared and Auto Level
rows alike.

The graph has input level on the horizontal axis and output level on the
vertical axis. Both display axes start at −75 dB, the TotalMix FX plot
origin over a 75 dB span, so the green segment below the expander
threshold keeps a visible width at every expander threshold in its
range, the default included. The curve has three coloured segments:

- green below the expander threshold: the downward-expansion range,
  where signals under the threshold are pushed further down by the
  expander ratio;
- blue between the expander and compressor thresholds;
- red above the compressor threshold.

The curve is cut off at the plot's output boundaries (−75 dB and
+24 dB) with interpolated crossing points: an out-of-range stretch
is not drawn, and the curve is never drawn flat along a boundary
(the §4.1 law). The output readings stand at the left inside over
their gridlines (−60, −40, −20, 0, and `+24` in the top strip),
so the vertical scale reads down the left side; the 0 reading
yields only when the plot is too short for it to clear the `+24`
reading above it, so two readings never overlap.

The graph area takes the central plot style (§4.4): one
configuration (the layout document's `plot_style` section) styles every slideout graph —
the EQ plot, this graph, and any future slideout plot such as
Room EQ, which takes the same background, grid, reference line,
curve width and label treatment by taking the same config. The
style is the deep plot background over the full graph area,
border-colour grid lines, the unity diagonal as the dim reference
line under the curve, and the curve at the plot curve width;
curve colours come from the one desaturation law (§4.5). The
input and output readings stand inside the graph area in the
style's label treatment, and `BYPASS` stands in the top-right
corner while Dynamics is off, as in the EQ plot.

Labels take the standard secondary text colour throughout. Only the
knob arcs carry section colour: compressor red, expander green, the
shared Gain/Attack/Release and Auto Level knobs the primary text
colour. The desaturation law is the shared one (§4.5): the plot
segments, shared knobs and compressor/expander arcs follow the `DYN`
enable; the Auto Level knobs and its button follow the independent
Auto Level enable, so the two sections dim separately. The
`auto`/`level` button stands vertically centred on the height of
the knobs beside it, so it aligns with the knobs, not with their
labels under them.

The header's hamburger button opens the same standard preset menu as
the EQ slideout (§4.2), for the Dynamics preset family (server family
1): Recall, Save, Import, Export, Factory, Reset, Rename, in that
order. Recall, Save and Rename list the served Dynamics preset
names — the default `Dynamics Preset N` label where a slot has
none — sixteen slots on every current profile. Factory lists the
fifteen factory preset names from the TotalMix FX factory name
table, in table order, on every profile.
Reset writes the factory Dynamics state as one complete block.
Import and Export use the shared effect-preset file format with the
`.tcdyn` extension (§4.2). In the mixer rows and the Quick view
the cards float as overlays anchored at the hamburger, exactly
as the EQ menu does (§4.2); in the Control Room they draw as
layers over the panel inside its own allocation. Every host
places them by the one menu law (§1.1): the main card's left
edge at the hamburger's left edge, expanding right, the submenu
right of the main card aligned with its parent item, the pair
flipping left at the host's visible right bound. No host widens
its allocation for the menu, so no strip ever moves when the
Dynamics menu opens.

Each knob writes the complete dynamics block for its channel.

## 7. FX panel

The FX panel is a column between the mixer rows and the right sidebar,
toggled by the `FX` knob in that sidebar and shown only on a backend with
the FX bus.  The knob lights while the column is out.
Reverb sits above Echo in one 180 px column.

The column opens and closes with the same constant-speed width tween as the
strip panels.
On open it slides out towards the left.
On close it slides in towards the control strip.

The FX column and the Control Room form one fixed block with the
control strip.
The block sits at the window's right edge.
It never scrolls.
The block adjoins the control strip.
The column and the Control Room move with the control strip.
Without the control strip they sit at the window's right edge.
The FX column slides over the upper area of the block.
The Control Room does not move while the FX column slides.
The block width is the union of its layers' own widths: the wider of the
FX column and the Control Room in three-row mode, their sum in two-row mode.
Each layer paints its own width only.
The control strip never slides over the FX column or the Control
Room.
Closing FX removes the column.
Closing FX keeps the Control Room in the block in three-row mode.
No area below the column is left empty while it shows.
With FX hidden, no rectangle shows where the column was.

Zone widths at scale 1 (ui_scale and sidebar_zoom apply as noted):

| Zone | Width |
|---|---|
| FX column | 180 × ui_scale, tweened 0..full |
| Control Room panel | 90 + assigned × 96 + 8, × ui_scale |
| Control strip | 170 × sidebar_zoom |
| Collapsed control strip | 34 × sidebar_zoom |
| Strips viewport | window − control strip − FX reserve − page pads |
| Outputs row viewport | ends at the Control Room's left edge |

Only the FX column reserves width beside the source rows.
The outputs row's viewport ends at the Control Room's left edge.
The Control Room panel is wider than the FX column whenever more
than one destination is assigned.
The Control Room rides right-aligned over the outputs row.
It never pushes the strips out of the window.
Each layer's background is opaque behind its own contents only.
Transparent padding outside the opaque wrapper positions the
Control Room while FX is hidden.

In three-row mode the Control Room sits beneath the FX column.
In two-row mode the Control Room stays in the outputs row against the
FX column's left edge.
The column is exactly two mixer rows high in every row mode: each row's
section header, strips and channel band, plus the gap between the rows.
In three-row mode it sits beside the hardware-input and
software-playback rows.
The hardware-outputs row runs beneath it in three-row mode.
In two-row mode it sits beside the sources and outputs rows together.

When the window is too narrow for the strips and the block, the
block slides over the rightmost strips.
The strips viewport keeps at least two strips of width.
The page right inset never consumes the whole strips area.
Initial frames with no window size yet keep the same minimum.
Its content scrolls inside that height when the panels are taller.
An open slideout keeps its position and is covered from the right.

| Band | Height |
|---|---:|
| Header (on switch + effect name) | 36 |
| Type row | 31.5 |
| Reverb controls | 208 |
| Reverb type-specific band | 98 |
| Echo controls | 300 |

Knob rows are 68 px apart and knobs are 49.5 px across. The compressed
pitch is deliberate: both panels together fit the two-row height
with no scrolling.
The echo band extends to fill the column exactly.
No slack shows below the echo panel.
The type row and the echo high-cut box are the central picker (§1.1)
with centred faces.
Reverb's volume fader occupies the right-hand column across the first
two knob rows.
Echo's volume fader sits beside its first two knob rows.
Echo's high-cut picker sits above its width knob.
The Echo panel's right-hand column carries the `FX` word and the
`in`/`out` meter pair below it, fed by the UCX FX bus power channels.
The word is vertically centred on the centre line of the first knob
in the card's left column. The pair is drawn like a
collapsed channel's stereo VU: the full strip's stereo VU column
centred in the column, level stripes outside the bars, and the same
canvas height as a channel meter, so every VU meter shares one scale.
The UCX reports FX overload per bar, and each bar carries its OVR segment
like a channel meter. While an effect is off, its knob arcs read in
light gray and its volume fader fill in the standard fader gray; the
effect colour appears only while the effect is on.

### 6.1 Reverb

| Control | Range |
|---|---|
| On | on/off |
| Type | Generation-dependent (see below) |
| PreDelay | 0..999 ms |
| Room scale | 0.50..3.00 |
| Volume | −30..+6 dB, vertical fader |
| Low cutoff | 20..500 Hz |
| High cutoff | 2..20 kHz |
| Smooth | 0..100 |
| Width | 0.00..1.00 |

The Type picker list depends on the reverb generation.
The generation law is in
[`TOTALCONTROL-MIXER-STATE-SPEC.md`](TOTALCONTROL-MIXER-STATE-SPEC.md) §5.6.
The current generation lists fifteen entries in wire order.
The entries are Small Room, Medium Room, Large Room, Walls, Shorty, Attack,
Swagger, Old School, Echoistic, 8plus9, Grand Wide, Thicker, Envelope, Gated,
Space.
Selecting a current-generation entry converts the wire index to the leaf index.
The legacy generation lists seven entries in leaf order.
The entries are Room 1, Room 2, Room 3, Room 4, Envelope, Gated, Classic.
Selecting a legacy entry sets the leaf index directly.
Leaf 6 is named Space in the current generation.
Leaf 6 is named Classic in the legacy generation.

The lower band holds the type-specific parameters, in the same knobs:

| Type | Controls |
|---|---|
| Envelope | attack 5..400 ms, hold 5..400 ms, release 5..500 ms |
| Gated | hold 5..400 ms, release 5..500 ms |

Other types leave the band empty.
Envelope and Gated hide Room Scale in the main rows.
Their Room Scale slots stay empty.
Leaf 6 shows Time in place of Room Scale.
Leaf 6 shows High Damp in place of High Cut.

### 6.2 Echo

The four knobs share one vertical centre line. The delay knob shows the
delay time inside it; the BPM readout sits at its underside/right without
moving the knob. `HC` sits left of a compact high-cut box; the box is only
as wide as its value, and the value text is centred. The FX `in`/`out` meters
sit to the right of the knob column, wider than a strip meter, and show an
overload segment at the top when the peak reaches full scale.

| Control | Range |
|---|---|
| On | on/off |
| Type | Stereo Echo, Stereo Cross, Pong Echo |
| Delay time | 200..2000 ms |
| Delay BPM | 30..300 BPM |
| Feedback | 0..100 % |
| High cutoff | Off, 16k, 12k, 8k, 4k, 2k |
| Width | 0.00..1.00 |
| Volume | −30..+6 dB, vertical fader |

BPM is a knob below the delay-time knob, coupled to it in the GUI:
it reads `60000 / delay` and writes the delay register,
`60000 / bpm`.
Only the delay time is sent to the device.
The width knobs are 0.00..1.00: 0.00 is mono and 1.00 is full stereo.
Double-click resets a width knob to 0.60.

### 6.3 FX Return

Each hardware output has an **FX Return** knob in its Settings panel,
−65..0 dB. A linked pair writes both channels.

## 8. Output balance

Hardware output strips include a balance knob, −100..+100. The linked fader
is the louder channel (the pair level). On the UCX the knob writes the output
balance register, independent of the pair volume. Splitting converts the pair
level and balance into the two channel volumes; linking recomputes both from
those volumes. A split/re-link round trip therefore preserves the pair level
and balance. A split pair keeps two independent volumes; its output strip
replaces the balance knob with `MONO` regardless of the linked state of the
input and playback sources.

For an unlinked output pair, the two channel volumes set the display.  The
pair level is the louder channel.  The balance is
`(right − left) / max(left, right)` in linear amplitude, in `−1 … 1`;
positive is right.  A linked event sets both channel volumes equal, so the
balance is zero.

## 9. Pan and balance

A split input or software-playback strip exposes pan into a stereo selected
submix; the knob writes the source's matrix cells for that submix. On a
linked pair the same knob is a balance derived from the two channel volumes,
and writing it changes the quieter channel's volume instead of a pan.

The T2 control follows the source channel and the selected submix:

| Source | Selected submix | T2 |
|---|---|---|
| mono input or playback | mono output | `MONO`, no knob |
| mono input or playback | stereo output | pan knob; equal-power law, -3 dB at centre |
| linked stereo pair | mono output | balance knob; one side attenuated, 0 dB at centre |
| linked stereo pair | stereo output | balance knob; 0 dB at centre |

The knob prints `C` at centre.  Otherwise it prints `L01`…`L100` or
`R01`…`R100`, zero-padded to two digits.

`MONO` is drawn in the same T2 box as the knob, so the rows below it do not
move. The rule applies to the strip's source: a mono source into a mono
submix has no left/right pair to place. A linked stereo pair into a mono
submix still has a balance, and a mono source into a stereo submix still has
a pan. A hardware-output strip uses its own link state instead: a split
output pair shows `MONO`; a linked pair shows its balance knob.

When the selected submix is one channel of a split output pair, a linked
pair's balance works on that one mono block. Its two source cells default to
hard left and hard right. The fader shows the pair level and writes it as
one pair-level intent; the knob shows the block's stored balance and writes
it as one pan intent. The device layer derives both source cells from the
level and the stored balance. Each mono output has its own balance and the
other block is not written. A mono source has one cell and no balance into a
mono target, so its T2 shows `MONO`.

Linking the output pair folds each source's natural cells — left source into
the left output, right source into the right output — into one pair level.
The pair level is the geometric mean of the two natural gains, and every
linked input and playback balance returns to centre. Cross cells are dropped,
and the per-block overrides and balances are cleared. Splitting again returns
each source's two mono blocks to hard left and hard right.

Balance is independent of the fader level: it keeps its value at 0 and is
applied when the fader rises. This applies to a linked input or playback pair
and to each mono block of a split output. A fader move on a mono block writes
the two source levels only; it does not write the block balance. The block
balance changes only on a pan gesture.

### 8.1 Routing mode: Submix and Free

The Options panel carries a `routing` selector — `submix` or `free` — matching
the host application's View Options > Routing Mode (UC manual §26.5.1). The same
selector appears in the Matrix header. There is no submix selector in the top
bar in any view: the selected submix is chosen on the hardware output strips
themselves, from each strip's routing field at its foot. The routing
field is the strip-bottom selector: its face is the strip toggle
button showing the selected bus, lit while open, with a downward
triangle at the button's right edge. It opens the central menu
card (§1.1) above the button with the current bus selected. The
card's left edge aligns with the triangle's right edge and the
card opens to the right over the neighbouring strips; at the
host's visible right bound the placement law flips it to the
button's right edge instead (§1.1). Selecting an entry closes the
card and applies the selection; a press anywhere else closes it
without applying.

| Mode | What a channel's fader edits | Submix selection |
|---|---|---|
| Submix (default) | The selected hardware output's routing for that channel | on the output strips |
| Free | That channel's own routing target; channels may target different outputs | per channel, in its routing field |

The modes differ only in which routing a channel is bound to. In both, a fader
edit changes exactly one routing.

The output strip's routing field offers the Main entry, which selects the
dest-0 Main display row instead
of a hardware output pair. Strips then bind to that row. Its level is the
maximum routed level and its pan is the mean contributing pan, per the mixer
state specification. A fader or pan write to the Main display row master-shifts
every routed send of that channel by the same delta. The Control Room Main
hardware submix is an ordinary selectable hardware pair and binds strips to
that pair.

In Free mode each channel pair carries its own routing target, shown in its
routing field. A linked pair selects one target for both of its channels; a
split pair lets each side select its own. Choosing a target in Free mode
changes only the routing field that opened the list: it never moves the global
selected output, so no other channel's target changes with it. In Free mode
clicking a hardware output strip's routing field does not select a submix and
does not change any channel's target either; the output row is inert for
routing.

When a bound pair is split, the fader edits one mono block of that pair.
In Submix mode it is the selected output block.
In Free mode the edited block is the side of the strip's chosen
destination element.
A mono strip chooses one output channel of a split pair.
A linked strip chooses the pair.
A strip that never chose a target falls back to its source parity
block, or to the left block for a linked pair.
The strip level, the strip pan and the write all use that block.

The routing field lists the channel's routings. The entry for the routing the
fader currently edits is in bold, and an entry carries a check mark while that
routing is active.

#### 8.1.1 Routing lifetime

A routing exists while its level is above −∞. Moving a fader to the bottom of
its range and releasing removes that routing: the target leaves the channel's
routing list and the Matrix cell becomes no routing. Dragging a Matrix cell to
−∞ does the same. Raising the level on an un-routed channel or cell creates the
routing again. There is no separate delete action.

The Trim control follows the same rule. It scales every routing of the
channel, so the strip's fader shows the effective level and reaches the
bottom with it. At the bottom, the routing currently shown reaches −∞ and is
removed; the channel's other routings keep their levels.

The free/submix distinction follows UC manual §26.5.1.

The Matrix cell shows:

| Cell | Meaning |
|---|---|
| Green | Routed at 0.0 dB |
| Grey with a number | Routed at another gain |
| Blue | Routed, muted |
| Red | Routed, phase inverted |
| Dark grey, no number | No routing, including a routing turned down to −∞ |

#### 8.1.2 Matrix crosspoints

Terminology: a channel pair is always 1/2, 3/4, so an odd (o) and an even (e)
channel. A pair can be linked or unlinked; unlinked, it is just two mono
channels labelled 1 and 2. It is still recognisable as a pair, but now
unlinked.

**Parity** means no more than "odd or even position in its pair": channel 1 of
a pair is odd, channel 2 is even. Every rule below is stated in terms of
parity, because that is the only thing that decides which cell a click writes.

The Matrix establishes a route between channels by clicking matrix cells. Both
source and destination can have one row (mono channel) or two rows (stereo
channel: a linked pair). These combinations determine how the Matrix behaves:

- **A. Source linked.** Clicking any of the pair's rows acts on the pair.
  - **A1. Destination linked.** Clicking any of the four cells writes 2
    blocks that route the odd input to the odd output channel and the even
    input to the even output channel. Parity is preserved: odd stays odd,
    even stays even.
  - **A2. Destination unlinked.** Clicking in any of the two columns writes a
    single block, from the source pair's odd or even mono channel to the
    channel of the same parity in the destination pair.
- **B. Source mono.**
  - **B1. Destination linked.** Clicking in any of the two rows writes a block
    that routes the mono input to the channel of the same parity in the
    linked output pair.
  - **B2. Destination mono.** Clicking the cell creates a route from source to
    destination.

In every case the parity of the source channel is kept, so an odd source
channel only ever reaches an odd channel and an even source channel only ever
reaches an even one.

**Only the cells a click would write are editable.** Every other cell of that
row is drawn inert and cannot be clicked, so the Matrix offers exactly the
routes the four rules allow:

| Case | Editable cells |
|---|---|
| A1 both linked | the odd-to-odd and even-to-even cells; the two cross cells are inert |
| A2 source linked, destination unlinked | in each single-output column, the source row whose parity matches that output channel |
| B1 source mono, destination linked | the cell on the destination pair channel matching the source's parity |
| B2 both mono | the one cell |

Mono Mode makes every cell editable again, addressing exactly the clicked
cell; it does not change what a crosspoint is.

The Outputs row is each output channel's own master volume, not a routing. It
always has a level, so it is never drawn as no routing and always shows its
value; only mute and phase change its colour. Dragging or wheeling one of its
cells changes that output channel's master volume.

The Matrix also edits with the mouse wheel. One notch steps the cell on the
RME fader curve (§2.6). Shift divides the step by four. The step starts from
the value the cell shows.

### 8.2 Signal model and submixes

Each hardware output is a bus. The selected output is the current submix;
every input and software-playback strip carries an independent send gain and
pan to that bus. The input/playback fader is the send level to the current
submix, not a single channel fader. The output strip's fader is the bus
master.

An unlinked input strip is mono: its fader writes only that channel's source.
A linked input pair is stereo: its fader writes both sources of the pair. The
UC front-panel command follows the same rule, using the mono/stereo flag in
the event.

A split output pair has two independent mono buses. Selecting one channel
selects only that channel's bus: only its strip takes the active surface, and
the input/playback send faders read and write that mono matrix column. A
linked output pair keeps the pair-level submix and stereo send model.

| Term | Normal mixing desk | Host application | TotalControl |
|---|---|---|---|
| Input gain / trim | Preamp trim before the channel fader and meter | Hardware preamp gain; the T button is Trim Gain mode, not a separate gain stage | Trim pre-gain, common to every send of the channel |
| Channel fader | One per channel, feeding the bus assignment | None | None |
| Send fader | Aux send, usually pre- or post-channel fader | Per-routing send gain; the fader edits the selected output | Per-submix send gain; the fader edits the selected output |
| Bus summing | Group, aux or matrix bus | Submix for one hardware output | Submix for one hardware output |
| Bus master | Group or aux master fader | Output strip fader | Output strip fader |
| Bus to output | Patch or assignment; one bus can feed several outputs | One bus per hardware output | One bus per hardware output |
| Input VU tap | After input gain/trim, before the channel fader | After preamp gain and optional Post FX, before the send fader; T does not change it | After trim, before the send fader |
| Output VU tap | Post-fader bus or output | Post-fader output bus | Post-fader output bus |

In the host application, T is the **Trim Gain** mode: it gangs the sends of one channel.
It is not a pre-gain and does not move the input VU. The host application therefore has
an input VU after the preamp and optional FX, not “before trim”.

In TotalControl, T is a true pre-fader trim. The send fader displays the post-trim
level, so its maximum is +6 dB plus the trim value at the +6 dB send limit. An
analog desk changes the meter and signal with trim but leaves the channel fader
in place; TotalControl moves the send fader so the post-trim level is visible.

For an analog input, the signal paths are:

```text
Normal desk:
input -> input stage / sensitivity -> preamp / trim -> channel VU
      -> channel fader -> pan -> bus assignment -> bus sum
      -> bus master -> output VU -> output

Host application:
input -> input stage / reference -> preamp gain (where present) -> ADC
      -> input VU (post-preamp; Post FX optional)
      -> send fader for the selected output -> bus sum
      -> output fader -> output VU -> DAC

TotalControl:
input -> input stage / reference -> preamp gain (where present) -> ADC
      -> trim -> input VU -> send fader for the selected submix
      -> bus sum -> output fader -> output VU -> DAC
```

The preamp gain is present on the UCX analog inputs 1–4. Digital inputs enter
after the preamp stage. In the host application, T is a send-fader mode, not a gain stage.
In TotalControl, trim is a host-side pre-fader gain after the ADC.

Control Room destinations (Main, Speaker B, Phones) are ordinary output buses
with their assignment controls. Cue/PFL to selects which monitoring output
carries the Cue signal; it is not a channel.

## 10. Motion

All strip panels open and close with a width tween at a constant 1 px/ms;
a wider panel takes longer instead of sliding faster:

- Settings, EQ, Dynamics and Trim grow and shrink beside their strip;
- the FX column grows and shrinks beside the mixer, or over its right edge
  when the window is too narrow for both;
- Route grows and shrinks as a raised picker;
- Quick view uses the same tween;
- switching Settings, EQ, Dynamics or Trim on one strip tweens directly from
  the current width to the new width.

Toggling Stereo tweens the second half of the pair between zero and full width
at the same speed. Channels to the right reflow with the tween.

Assignment add, clear and replace move at the same 1 px/ms speed. A
destination change that keeps the Control Room channel count unchanged does
not animate.

## 11. Stereo link

Linking an input pair uses the left channel as the reference for mute, solo,
phantom, Inst, Level, reference level and AutoSet. It also copies the left
channel's FX send, low cut, EQ, dynamics and AutoLevel settings to the
right. The linked gain knob follows §3.2.1. Phase remains per-channel.

Linking does not copy or flatten the two channel volumes: the linked fader
displays the louder channel, and moving it shifts both channels by the same
dB offset so their difference is preserved.

The linked balance is derived from the two channel volumes:

```text
balance = round((right - left) / max(left, right) * 100)
```

The knob sets the quieter side's volume and leaves the louder side at the
pair level. Splitting sets the two pans hard left and hard right; split pan
changes do not alter the balance because the balance lives in the channel
volumes. The same rule applies to software-playback and hardware-output
pairs.

Software-playback pairs link as a host grouping. Mute and solo copy from left
to right; FX send remains per-channel and MS processing stays a pair control.

Hardware-output pairs link with the output stereo words. Mute, FX return,
low cut, EQ, dynamics and AutoLevel copy from left to right. The two channel
volumes encode the pair level and balance. The output reference level is a
line-output group value, not a per-pair link value. Phase L and Phase R keep
independent states across every transition. A pair assigned to the Control
Room is always linked and never splits.

## 12. Control Room

The Control Room is shown for models with a mapped monitoring path; the
Babyface-classic omits the section and the Options entry until its host-side
Control Room writes are implemented. On a mapped model the panel is flush with
the mixer's right edge beside the FX column. The panel is exactly one strip
tall, so its top and bottom align with the hardware-outputs row's header and
strips. It carries no scrollbar and no channel band: it always shows in full,
and the page background shows below it. Its button stack is one channel wide; every button in the stack has
the same width and height, and its label is centred. Long labels use the next
smaller type tier. The stack runs, top to bottom:

| Group | Controls |
|---|---|
| dim / recall / speaker B | Dim, Recall, Speaker B |
| mono / talkback / ext. input / mute FX | Mono, Talkback, Ext. input, Mute FX |
| bottom | Settings, immediately above Assign |

A control the active backend cannot drive is hidden. Its button-sized slot
stays empty, so the controls around it do not move. `mute FX` occupies the
slot after `ext. input`; hiding it leaves that slot blank.

Engaged monitoring buttons use the dark face, orange text and 1 px orange
outline. Recall has no latched state and uses the normal press feedback;
Settings stays lit while its dialog is open, and pressing it again closes the
dialog. `assign` is a selector, not a
monitoring button: it uses the same compact row and white drop decoration as a
strip's output-bus trigger, and its row stays lit while the menu is open.

Recall acts on the assigned Main Out pair. Dim attenuates the assigned Main
Out pair. The Phones outputs are not affected. Without an assigned Main Out
both controls leave the mix unchanged and never fall back to a Phones pair.

Dim saves the current Main Out level, lowers Main Out by the configured Dim
amount and engages the device Dim state. Turning Dim off restores the saved
level. A Main fader move while Dim is engaged changes the audible level but
not the saved pre-Dim level; turning Dim off returns to the saved level.
Changing the Main Dim amount while Dim is engaged re-applies the new amount
to the saved level. Reassigning or clearing the Main Out or Speaker B releases
Dim first.

Recall sets the underlying Main Out level to the configured listening volume
once; it does not latch. When Dim is engaged, Recall updates the saved pre-Dim
level and the current dimmed level together.

Dim and Speaker B are part of the current mix and a snapshot. A scene
captured while Dim is active stores the pre-Dim speaker levels and the Dim
amount; applying it restores those levels and engages Dim once. Speaker B
keeps its saved monitor path and is applied after the saved assignments.
Speaker B requires assigned Main and Speaker B outputs; its button switches
the monitor routing between those pairs, and clearing the Speaker B
assignment also clears Speaker B. Without both assignments the Speaker B
button stays visible but disabled, and in the Assign menu the Speaker B row
stays visible but grayed and inert; assigning Speaker B needs a Main first.

Every Control Room state change reconciles the monitor state with the
assignment: a monitor control that needs an assigned pair is cleared when the
pair is missing, and the inactive monitor pair is muted. The assignment is
established before the saved monitor state is restored, so a scene saved with
Speaker B or Dim active comes back active, and establishing
an assignment never fails because a monitor control is still active.

LINK replaces CUE on the Speaker B strip and gangs the Speaker B channel to
Main as a fader group. Moving either fader moves the other by the same dB
amount, preserving the relative offset between them. The FX-return fader is
ganged by the same rule. Dim and Recall apply the same dB change to Main and
a linked Speaker B. LINK uses the stereo button style and lights orange while
engaged. With the link off, Speaker B keeps its own level. The link leaves
the Phones outputs unchanged.

Mono is a latching monitor check: it attenuates the active monitor output's
left and right sides by 6 dB, sums them and feeds the result to both sides of
that pair. It does not raise a centred signal. It does not mix the Phones
outputs. Mono is stored in the device scene.

Mute FX is a latching scene control. It saves the FX-return levels of the
Main Out and Speaker B pairs, writes `-65 dB`, and restores the exact saved
levels; it does not switch the Reverb or Echo processors off. Phones is not
modified. Both monitor pairs are muted so the action stays in effect when
Main and Speaker B switch.

Ext. input is a latching runtime control. It replaces the Main Out and
Speaker B submixes with the stereo hardware-input pair selected in Control
Room Settings at the configured gain, and mutes their FX returns. Releasing
restores the normal monitor submixes. Phones keeps its own mix. The button is
disabled until a source pair is configured. Changing the source or gain while
active re-engages the path.

With `PFL replaces Solo`, each input and playback strip's Solo button is
labelled `PFL` and routes the channel pre-fader at unity to the Cue/PFL
target, with the target's other sources and FX returns suppressed. The PFL
state is independent of Solo and is kept when the mode changes. The global
Solo master shows `F` while a PFL is active and `S` otherwise; it turns active
PFL channels off and does not restore them. `Exclusive Solo/PFL` keeps one PFL
control and one Solo control active.

Control Room channels are always stereo. An assigned pair is linked and
cannot be unlinked, so the Settings panel's `STEREO` control stays engaged
and does nothing; a split pair is linked when it is assigned. `Set all
channels mono` leaves the assigned pairs linked.

### 11.1 Assign

`assign` opens a two-level menu. The first level lists the monitoring
destinations in this order, using the same names as the Control Room channels:

| Destination | Device |
|---|---|
| Main | output mode word `0xNN02` bit 1 on the chosen pair |
| Speaker B | the same bit, plus control-room state word `0x3d00` naming the active monitor pair |
| Phones 1..4 | host-side; the unit receives nothing |
| Cue/PFL to | host-side; selects the Cue/PFL monitoring target |

The first level lists exactly the destinations the served unit offers.
Main is always listed. Speaker B is listed exactly when the unit carries the
Speaker B monitor path. One Phones entry is listed per Phones path in the
unit's profile. A destination the unit does not offer is absent from the list.

The Speaker B row needs an assigned Main. Without one it stays in the list
but is grayed and inert: clicking or hovering it opens no second level.

The Cue button on a hardware output copies that output channel's submix into
the selected Cue/PFL target, replacing the target's sources. A linked pair is
one output and carries one cue; a split pair carries one cue per channel.
It is exclusive across outputs. Releasing Cue, moving it to another output,
or changing the target restores the previous target submix and FX returns.

The second level for an output destination lists hardware channel pair
names—`None` first, then every hardware output in display order, the
current output highlighted as the active item. Pair names follow the
View → Names law (§15): `orig.` shows factory names. `user` shows a
custom label where one exists and the device name where none exists.
Choosing `None` clears the destination. Main Out is the exception: it
always holds a pair, defaults to AN 1/2 and offers no `None`, so
Speaker B can never be the only Control Room channel. Both levels are
cards from the central menu widget (§1.1): each is as wide as its
widest item, and labels are left-aligned at the font setting's size.

The HARDWARE OUTPUTS indicator spans only the hardware output strips; the
CONTROL ROOM indicator spans only the Control Room channels and its rule
starts after the title text. Neither stretches into the other's section when
the Control Room overlaps the output row.

Clicking a first-level destination opens and pins its second level. Hovering
an unpinned first-level row opens or switches the second level without
pinning it. The second level closes only when an item is chosen, a click lands
outside the menu, or `assign` is clicked.

`Cue/PFL to` stays in the Assign list. Its sublist is Main plus every Phones
destination except the last Phones path (`Main`, `Phones 1`, `Phones 2`,
`Phones 3` on a four-Phones-path unit); it has no `None`; the current
target is highlighted as the active item. Choosing a target changes only where Cue/PFL is monitored; the
same target controls PFL monitoring. It assigns no hardware output, moves no
channel and creates no Control Room slot. The target is host-side and stored
with the GUI preferences.

The menu opens immediately left of the bottom `assign` button and covers the
section's channels while it is open. The second level opens to the left of the
first level.

Control Room slots run left to right: `Phones 1`, `Phones 2`, `Phones 3`,
`Phones 4`, `Speaker B`, `Main`. `Main` is beside the buttons. There are no
empty slots: every hardware output is either assigned in the Control Room or
unassigned in the Hardware Outputs row.

Control Room channel names are predetermined and are exactly the first six
Assign names: `Main`, `Speaker B`, `Phones 1`–`Phones 4`. They are user-type
names over the factory channel names: in `user` mode a Control Room strip
shows its destination name; in `orig.` mode it shows the assigned pair's
factory channel name. They are not user editable; clicking the name selects
the channel but never opens the rename field. The Assign menu uses those
names in its first level and pair names under the View → Names law in its
second level.

Assigning a pair moves its channel out of the Hardware Outputs row into the
Control Room section, named for its destination, and the panel widens to hold
it. Clearing the destination returns the channel to the Hardware Outputs row
in its original position. Changing an output from one destination to another
keeps the fixed slot order: when the Control Room count does not change, the
strip takes its new destination slot and its name changes without animation.

The section carries its own `control room` title in the same line as the
HARDWARE OUTPUTS label. The title starts at the section's leftmost channel,
and a gap separates the two titles when the row has room to spare for it.

A Control Room channel's slideout opens to its right like any other. The
section shifts its own channels left by one slot to make the space, and its
left edge may overlap the channel row, which never moves.

Control Room channels are ordinary hardware outputs for routing too: clicking
one selects that output's submix and it takes the same brighter surface as any
other output does, which is how the manual describes every hardware output
("click on the Hardware Output channel ... This channel turns brighter, means
it is selected as current submix"). The Main output is a submix like any
other; FX Send can follow it.

Only the current submix takes the brighter card. Selecting a channel for
editing — with the mouse, the unit's front panel or a remote — draws no border
or tint on the strip; the front panel and the remote show their own selection.
The selected channel is the target for cursor-key nudges and typed values, and
it never joins or clears the global fader group.

Hovering a strip draws its 1 px silver outline and soft glow, so the click
target is clear before the click. The channel name takes the primary text
colour while its strip is hovered. At rest the channel name takes a tone
halfway between the secondary and primary text colours. The outline
follows the pointer and is not a persistent selection. The meaningful
multi-channel selection is the global
fader group, shown by its members' cap colour.

Every click on a hardware output counts, not only the strip's empty surface:
its mute and cue switches, its slideout buttons (gear, EQ, D), its fader and
its name field select that output the same way, and the visible submix
switches to it. Clicking any of an output strip's controls focuses that
output and shows its submix; the global fader group is left untouched.

### 11.2 Assignment motion

An assignment change is one combined flow. Every affected strip, slot and row
gap starts in the same frame and moves at the same constant 1 px/ms as the
other panel transitions. Parts with different travel distances finish at
different times; there is no separate Control Room timing.

Adding an assignment slides only within each row; the channel does not
travel between the Hardware Outputs row and the Control Room.

- The output strip leaves the Hardware Outputs row, and the strips to its
  right slide left by the vacated width.
- The Control Room grows by one slot; the new slot takes its place in the
  fixed order; the slots to its left slide left; the slots to its right stay.
- The channel appears in its new Control Room slot.

Clearing an assignment reverses the row-internal motion: the Control Room
slots to the left of the removed slot slide right, the panel shrinks, and the
strips to the right of the channel's original row position slide right to open
the gap. The returning channel fills that gap from its right edge as the gap
opens; it is revealed progressively rather than appearing at full width.

Replacing an occupied destination, or changing an output from one destination
to another, keeps the Control Room channel count unchanged and therefore does
not animate. The fixed slot order is recomputed immediately; the channel and
its name appear in the new destination slot.

A split output pair moves as one dual channel. If a channel has an open
slideout, the slideout travels with it and stays open. The Hardware Outputs
row makes room for the strip plus the slideout; when there is not enough room,
the rightmost channels pass under the Control Room, which always remains
visible. At the destination the usual slideout rule applies: it opens to the
right, and the Control Room shifts its own channels left by one slot.

The moving channel is drawn once, above the rows and panel, and accepts no
pointer input until it settles. No motion runs when assignments are restored
from preferences at startup.

The Main and Speaker B assignments are application configuration stored with
the GUI preferences. A scene load or reapply keeps the live assignment; a
scene's stored assignment does not move the Control Room destinations.

The front-panel volume knob follows the output selected on the unit's display,
not the Control Room Main assignment; `PH` always addresses channels 7/8.

### 11.3 Control Room Settings

`settings` opens the settings window (§16.10) on the Control Room tab.
Changes apply as they are made. The page carries a `Default` action that
resets every row to its default. `Escape` or a second press of `settings`
closes the window. There is no draft and no `OK`/`Cancel`.

| Section | Controls |
|---|---|
| Talkback | Input, Dim |
| Listenback | Input, Dim |
| Main Out | Recall, Dim, External Input, Gain |
| Solo / PFL Mode | Live Mode, PFL replaces Solo; Exclusive Solo/PFL Mode |

The Speaker B link is the LINK button on the Speaker B strip (§12), not a
setting in this panel.

The input lists start with `None`, then the mono hardware inputs by their
device names. External Input lists stereo hardware-input pairs. The five
level controls have a `-65.0 … 0.0 dB` range and a one-decimal value
display. The controls store 101 values in position space.
Positions 0 to 30 store integer dB from −65 to −35.
Positions 31 to 100 store half-dB values from −34.5 to 0.
The slider moves in whole positions.
The wheel moves a level control by one grid step per notch.
Shift has no finer step on these controls.
A stored off-grid value displays at the nearest grid position.
An edit quantizes the stored value to the grid.

Changes store the settings in TCS-state for the selected device as they are
made. The settings are TCS-state, not part of the GUI config, undo stack or
OSC scene state. While the dialog is open, a publication carrying served
values older than the last local edit does not overwrite the edited fields.
A field adopts the served value when the echo of the edit lands, and in
every case once the edit is no longer fresh.
`Dim`, `Speaker B`, `Mono`, `Mute FX`, `Cue` and the sample rate are
TCS-state and can be part of a scene. Active Talkback is momentary and starts
off when a scene opens; the per-output Talkback receive flags live in
TCS-state. External Input and the PFL listening set are TCS-state. The unit's
six setups and device serial number remain device state.
External Input source/gain and the Solo/PFL modes are stored as settings and
applied to the running device as they change.

## 13. Latency display

The Audio tab's AUDIO ENGINE group (§16.10)
has a `Latency in` row and a `Latency out` row. `Latency out` carries the
tooltip "Latency out (host to analog output)"; `Latency in` carries "Latency
in (analog input to host)". Both are
fixed blocks in the value column, aligned with the pickers: the caption
column carries the label, the first line the total (`x.x ms`, one decimal,
secondary grey), and the contributions in milliseconds below. The formulas
and terms are in the manual §14. Both readouts use the dialog text size
and its scale, like every neighbouring settings row (§16.11.1); they do
not use the UI scale.

`Latency out` is shown when the device has a measured latency personality:

```text
Latency out = snd_pcm_delay + A(rate)
```

`snd_pcm_delay` is the live playback ring plus the in-flight URBs; A is the
device output path. On UCX IF0 and IF5 it is the vendor DA delay (7 samples)
plus half of the measured digital remainder. On a measured personality at a
rate without a measured span, A is the horizon model: bus delivery plus
output converter. A device without a measured personality shows `—` for
`Latency out`. The live host term is split into ring fill
and in-flight queue, so the queue is counted once. The host term's label
follows the authority: `graph` on the PipeWire and JACK paths, `ring` on
direct ALSA. While idle, the graph quantum is the host term.

`Latency in` is shown when a capture stream exists and the rate has a
measured device span:

```text
Latency in = capture snd_pcm_delay + B(rate)
B(rate)    = D(rate) - A(rate)
```

D is the device span measured by the output-5 to input-5 loopback, after the
capture start-alignment correction. On every measured personality, D is
stored after the live host queue is removed, because the queue is already in
the live playback and capture delays. The UCX IF0 and IF5 split uses the UCX
converters: DA is 7 samples; AD is 14 at 1x/2x and 11 at 4x. The UC split uses
the UC converters: DA is 28 samples; AD is 43.2 at 1x/2x and 38.2 at 4x. The
digital remainder is split symmetrically. Only D is directly measured; the
converter half is vendor data and the digital remainder is the model. A rate
without a D measurement shows `—` for `Latency in`; `Latency out` falls back
to the horizon A on that personality.

| Rate | UCX IF0 A | UCX IF0 B | UCX IF0 D |
|---|---:|---:|---:|
| 32 kHz | 29 | 37 | 66 |
| 44.1 kHz | 33 | 40 | 73 |
| 48 kHz | 34 | 42 | 76 |
| 64 kHz | 44 | 52 | 96 |
| 88.2 kHz | 52 | 59 | 111 |
| 96 kHz | 54 | 62 | 116 |
| 128 kHz | 77 | 82 | 159 |
| 176.4 kHz | 83 | 88 | 171 |
| 192 kHz | 97 | 102 | 199 |

The values are measured at the four-packet ISO default.

| Rate | UC PC A | UC PC B | UC PC D |
|---|---:|---:|---:|
| 32 kHz | 52 | 67 | 119 |
| 44.1 kHz | 52 | 67 | 119 |
| 48 kHz | 52 | 67 | 119 |
| 64 kHz | 72 | 87 | 159 |
| 88.2 kHz | 72 | 87 | 159 |
| 96 kHz | 72 | 87 | 159 |
| 128 kHz | 111 | 122 | 233 |
| 176.4 kHz | 111 | 122 | 233 |
| 192 kHz | 111 | 122 | 233 |

| Rate | UC AP A | UC AP B | UC AP D |
|---|---:|---:|---:|
| 32 kHz | 48 | 63 | 111 |
| 44.1 kHz | 51 | 67 | 118 |
| 48 kHz | 53 | 68 | 121 |
| 88.2 kHz | 71 | 86 | 157 |
| 96 kHz | 74 | 89 | 163 |
| 176.4 kHz | 106 | 117 | 223 |
| 192 kHz | 115 | 126 | 241 |

The UC PC 192 kHz D uses one endpoint pair's queue; the reported backlog uses
the pair that is behind. The UC PC table covers 32–192 kHz; the UC AP table
covers 32/44.1/48/88.2/96/176.4/192. Other rates on these personalities show
`—` for `Latency in` and the horizon A for `Latency out`.

The queue split uses the live playback fill from the driver `SNAPSHOT`: the
USB term is `snd_pcm_delay - ring fill`. The split changes only the labels;
the total is `snd_pcm_delay + A`. The capture host term is the live capture
`snd_pcm_delay`; the device-in term is B. The values are frames. The tray
settings dialog averages the last four one-second delay samples at the same
rate and period for each host term: a single sample swings by a whole period
with the fill cycle and inverts the ordering between buffer settings.

The UCX **IF5** (interrupt) transport has its own device span. Its short URB
keeps the host queue small, and the live `snd_pcm_delay` counts it. D is the
unit span alone; A and B use the same vendor converter split.

| Rates | IF5 A | IF5 B | IF5 D |
|---|---:|---:|---:|
| 32, 44.1, 48 kHz | 33 | 41 | 74 |
| 64, 88.2, 96 kHz | 52 | 60 | 112 |
| 128, 176.4, 192 kHz | 94 | 98 | 192 |

The calibration is per personality and rate. A firmware or device-path change
needs a repeat measurement. The UC PC values cover 32–192 kHz; the UC AP
values cover 32/44.1/48/88.2/96/176.4/192. The UCX IF0 values cover
32/44.1/48/88.2/96/176.4/192. The UC split uses the UC converter delays; the
UCX IF0/IF5 split uses the UCX converter delays. Both use a symmetric digital
remainder. The loopback is an electrical output-5 to
input-5 connection, not an acoustic one.

Below it, **Diagnostics** lists the kernel transport error counters in
three sections by reset behaviour (§4): **Scheduling** (`underrun /
overrun`), **This stream** (`usb`, `bad packets`, `feedback`) and
**Session** (`recover`, `gaps`, `rate mismatch`, `pointer`, `events
dropped`). The Scheduling and Session sections are cumulative: they count
since the driver attached or the last reset, and `reset` clears them. The
This stream section is per-run: its counters reset when the stream
restarts — a rate or quantum change, or a recovery — so a switch does not
carry stale detail into the new run, and the startup/rate-switch packet
burst is excluded. A stream restart is not a player start/stop: the Pro
Audio node stays running between player sessions, so restarting a player
does not clear the per-run counters. `reset` rebaselines the per-run
display too, so every row reads zero after a reset. The USB
consecutive-error gauge (`urb_errors`) is a gauge, not a count, and is not
displayed as a total. Counting runs continuously regardless of the drawer.
`in` is device→host and `out` is host→device; `underrun / overrun`, `gaps`
and `bad packets` show both. Row labels are plain; tooltips carry the
meaning and reset class; the manual carries the full meaning and
mitigation.

## 14. State references

TCS-state contents, TCS settings, GUI config, autosave, restore and the split
between TCS-state, TCS settings, GUI config and layout definitions are defined
in [`TOTALCONTROL-STATE-SPEC.md`](TOTALCONTROL-STATE-SPEC.md). This
specification only names the visible surfaces: eight snapshot slots, six
layout slots, the Scene menu and the TCS settings surface.

The serialized mixer-state type is called `Scene` in code. The interface uses
**current mix** for TCS-state, **snapshot** for a saved mix in a slot,
**scene** for an exported `.tcscene`, and **device setup** for the unit’s six
slots. There is no combined workspace file. The Scene menu loads and saves
scenes; the GUI config is automatic.

TCS owns the startup mismatch. It holds the device, captures the pre-connect
read-back and stores the chosen direction. The TotalControl GUI presents the
dialogs on TCS's behalf, on any host. The tray shows the pending state and does not answer.
The comparison, the applied choice and the stored policy stay
in TCS. The decision is stored per group and per unit in TCS settings.

The startup mismatch dialog lists the decoded differences as a bullet list. On
the UC it appears when the captured device settings (input switches and
reference levels) differ from TCS-state; the UC mixer is not compared. On
the UCX it appears after the pre-connect read-back has been compared. The
comparison covers the channel and FX settings. It establishes the unit's pair
link state first, normalises the saved state for that link state, and compares
only the member the linked read projection serves. A linked pair therefore
produces one item for each pair-wide difference, not one per side. The
hardware-input mixer-send group is decoded from the same dump as a typed cell
comparison. It is offered after the channel choice establishes the link, trim
and No-Trim predicates. The mixer-send comparison decodes each record to
float dB and pan. A level difference above `0.07 dB` or a pan difference
above `0.007` is a difference. A value at or below `−65 dB` is off and
is no difference.
The Main Out and Speaker B assignments, the Speaker B switch, Dim, the
output-mute enable, the Mono flag, the pair links, the reverb and echo
blocks, the
External Input and Talkback/Listenback sources, and the Mute FX flag are
TCS-side and are not device differences. The pair links and the reverb and
echo blocks take the unit value under both answers.
Enter activates the default answer, the TotalControl settings.
Escape dismissal leaves the default answer.
One always-answer covers both dialogs.
More than six differences are shown
in a fixed-height scrollable list box instead of letting the dialog grow
beyond the window. A long error is shown in a bounded scrollable box with its
own copy action.

The tray shows the pending question only as a status card: the unit name, an
"answer in the GUI" line, and any error. It carries neither the decoded list
nor choices.
The GUI presents the two dialogs in sequence, each with its group's list.
The first visible full GUI presents.
Visible means: a window exists, it is not hidden, and the compositor
confirms it is not minimized.
A GUI whose window is not visible does not present.
It retains the offer.
It presents on regaining visibility.
The presenting GUI raises its window when it presents.
Behind the dialog the mixer shows the TCS-state reference.
The chosen answer is applied before
the unit is advertised; the GUI choices are disabled and both surfaces read
`Applying the chosen state` while it is written. A decoded difference that
remains after the write is shown as a synchronization warning on the served
unit; TCS does not hide it.

The dialog choices use TotalControl wording:

| Choice | Effect |
|---|---|
| Use TotalControl settings (default) | Write TCS-state to the unit. |
| Use device settings | Adopt the unit's values in TCS-state and keep them on the unit. |
| Always use TotalControl settings and do not ask again | Write TCS-state and suppress this group's dialog for this unit. |

The channel and FX dialog comes first. Its choice fixes the input link state
before the mixer dialog compares the sends. An “Always” choice stores the
policy for that group and unit; the other group still asks unless its stored
policy also covers it. The startup settings set both groups' policies.

## 15. Control invariants

- Every channel control has a defined effect in the mixer model and its device
  path.
- Every button centres its label horizontally and vertically in the button
  face; an icon-only button centres the icon. This covers dialog actions,
  view tabs, segmented cells, group storage cells and glyph buttons. The
  items of an opened menu or listbox are the exception: their text is left
  aligned in the row so a list reads as a table of choices.
  The label line box is tightened to the font size so descender space cannot
  push it above the visual centre. A button that sizes itself around its text
  must not fill the row: fill the content box only where the button has a
  fixed or externally sized face. Structured controls that arrange several
  elements — the device card, panel headers, the brand lockup and the assign
  selector — keep their designed arrangement instead of being treated as one
  label. The three masters use the normal strip-button style at a taller
  height. The group storage cells and the groups card's edit and clear
  buttons use the strip `M` button height and font, and still fill the
  card width.
- The sidebar face is the unfocused output strip card colour.
- The sidebar FX control is a button with the text `Show FX`.
  The button has the size of the `excl. solo` cell.
  The button is lit while the FX panel is open.
- The `Show FX` button stands in the row's left column, at the
  `excl. solo` cell's width. Directly behind it (immediately to
  its right, on the sidebar face, with no track behind the value)
  a slot exactly as wide as `100%` at the value's font size shows
  the DSP load as a percentage value from 0 to 100.
  The value is right-aligned in its slot, so its units and its
  decade digit stay in the same place at every value.
- The Options panel rows are `rows` (`3`/`2`), `names`
  (`user`/`orig.`), `routing` (`submix`/`free`) and `meters`.
  In `user` mode a strip shows its custom label where one exists.
  In `orig.` mode a strip shows its factory profile name.
  Linked-pair bus labels follow the same law.
  Control Room strips follow the same law: `user` shows the destination
  name, `orig.` shows the assigned pair's factory channel name.
  The Assign second-level pair names follow the same law.
  The `user`/`orig.` choice is always selectable.
  The `meters` row carries two independent toggles, `post fx` and
  `rms`. Neither excludes the other. Both share the slot-button
  height. Both choices are GUI-local presentation state.
  The `rms` toggle selects the source of the strips' numeric strength
  readout: off reads the peak word; on reads the RMS display level
  (the same level the bar draws, under the `RMS +3dB` setting;
  §2.7.1). The meter bars always follow RMS.
  The `post fx` toggle, shown only when the backend carries both
  meter taps, selects the post-effects tap for bars and numeric
  readouts alike instead of the standard pre-effects tap (§2.7.1).
  Below `routing` the card carries two mode toggles, `excl. solo` and
  `live`. `live` is Live Mode (`PFL replaces Solo`); `excl. solo` is
  `Exclusive Solo/PFL`, both as in the Control Room settings. They are
  TCS-state, not view state: a press sends the control-room change and the
  served flag adopts the result, so every client shows the same mode. Each
  toggle lights its own cell in the shared segment track while its mode is
  on, like the card's other option rows. No button in the card carries an
  illuminated outline. The two toggles are independent.
- The Options segmented rows and the two mode toggles share the slot-button
  height (`SLOT_BTN_H`), so every button in the card stands at one height.
- Sidebar labels use `TEXT_SM`, the Options caption size.
  Status dots, panel chevrons and the dirty dot keep their smaller
  glyph sizes.
- In Matrix view the control strip shows the device card,
  Undo/Redo, the global masters, Mono Mode, Snapshots and Groups.
  Show FX, Options and Mixer Layout are absent there.
  The Matrix view shows no FX column and no Control Room.
- The device chip names the proprietary transport in full:
  `Interrupt` or `Isochronous`.
- The snapshot, group and mixer-layout slot buttons share one
  height: the Mix1 cell height.
- A second press on a snapshot or mixer-layout slot button renames the
  slot in place: the cell becomes a text field at the button's height.
  Enter keeps the typed name. An empty name restores the slot's default
  label. Escape drops the typed name. The name is written to the same
  store that serves the slot, so every client renames together.
- The active snapshot slot follows the served current snapshot: a store
  or recall from any client lights the same slot in every GUI. A slot
  picked locally as a store target keeps its selection until a served
  store or recall replaces it.
- The snapshot dirty dot follows the flag TCS serves on the engine-status
  plane.
  An edit from any origin marks every tc-client GUI dirty.
  A store or a recall that makes the mixer match the slot clears it in
  every GUI.
- A mixer-layout slot modified since it was recalled or stored carries
  the dirty dot. Collapsing or expanding a strip marks the active
  layout dirty. A store or a recall clears the mark.
- A stored layout slot reads as stored in every TC GUI, including a
  layout that hides no channel. Slot occupancy is server slot
  presence, not a served mask bit.
- A layout store captures each channel's hide state. A layout
  recall restores it in the GUI that asked.
- A snapshot recall changes mixer values only. It leaves hidden
  strips, controller visibility and channel trims unchanged.
- The Snapshots panel carries the slot grid and the store action only.
  The snapshot load preferences live in the settings SNAPSHOTS section
  (1.3): `Include Record/Play` and `Include Groups` are off by default,
  `Include Room EQ` is on by default, and `Do not load` defaults to `—`.
  All four preferences are GUI-local in every mode. Changing one affects
  only this window. A recall from this window sends the preferences to
  TCS as parameters of that recall. TCS stores none of them.
- Channel trims are server state in tc-client mode. Every TC GUI
  shows the server's trims. The remote-controls masks are GUI-local
  in every mode: a publication never overwrites them, and a dialog
  edit or Cancel changes only this GUI.
- Engaged controls use their defined style: orange outline for Stereo, Inst,
  AutoSet, FX Return and Loopback; green outline for Phase; orange arc for
  gain, pan and output balance; solo colour for Dynamics.
- Settings, EQ, Dynamics, Trim and Route panels use the same height as their
  strip.
- Panel and row transitions use the constant-speed width tween.
  The four sidebar panel bodies collapse and expand with the same
  tween law applied to their height: the body is clipped to the
  tweened height while the tween runs, and leaves the layout once
  a close settles. The tween's full distance is the body's
  measured natural height.
- The right sidebar remains visible while expanded, at every window width.
- Menu items and dialog body text use `theme::TEXT_DIALOG` at the
  menu scale.
- Settings stand in the GUI-owned settings window (§16.10). The remaining in-app dialogs are modals over a dimmed scrim, anchored below the top bar (§16.11).
- The three channel rows scroll together under one horizontal slider.
- Phase, pan, output balance, dynamics, FX and loopback survive scene recall.
- Output balance survives output-fader movement.
- Trim is a pre-fader gain that attenuates every send of a channel. It adds
  no device register; the value is applied when each send is written. `T` is
  the first icon in the strip's column on hardware inputs and software
  playbacks; it lights while trim is below 0 dB.
- The fader displays the post-trim level: `displayed = send × trim`. With
  the send limited to +6 dB, the fader's maximum is +6 dB plus the trim
  value, and moving trim moves the fader cap with it. The send written to
  the device is `displayed / trim`, so the audible level remains the fader
  value.
- Input and playback meters are post-trim: a constant input tone falls and
  rises with the trim value. Output meters read the device output pages
  (standard tap pre-effects, Post FX tap post-effects).
- Width is host-side and has no width register: it rewrites the pair's
  matrix cells. Playback stereo/mono, No Trim and Talkback receive are
  host-side and do not produce device writes. On the UCX Mono writes the
  monitor flags `0x3f9e` and `0x3f98`; on the UC it rewrites the active
  monitor pair's matrix cells.

## 16. TCS tray surface

The TCS tray is the `TotalControl-tray` process: a StatusNotifierItem with an
iced popup. It is an interactive tray applet, not a daemon. Starting the tray
starts TotalControl (TCS) once; the tray starts it again only on an explicit
unit selection and never restarts an exited server on its own. TCS requires
the tray (see [`TOTALCONTROL-SERVER-SPEC.md`](TOTALCONTROL-SERVER-SPEC.md)
section 2) and waits while no unit is present. Quit stops TCS cleanly,
disconnects the GUI and Remote clients, then exits. The server launches the
same-host GUI as its child on every new device adoption; the tray checkbox
only launches, shows or hides it. Without a StatusNotifier host the popup window replaces the icon: it
starts pinned, it reopens when closed, and only Quit removes it. The tray
surface is otherwise identical in both forms.

The popup presents one TCS state: `Stopped` while the server is starting,
`Starting <model>` during a switch, `Running`, `Mismatch`, `NoDevice` or
`Failed`. The server state machine behind this model is defined in
[`TOTALCONTROL-SERVER-SPEC.md`](TOTALCONTROL-SERVER-SPEC.md).

In `Mismatch` the popup shows the pending startup card as status only: the
unit name and an answer-in-the-GUI line, with neither the decoded differences
nor choices. The comparison and the stored choice stay
in TCS; the tray only reports the pending state. The GUI presents the dialogs.
A foreign
GUI such as RME Remote never displays this card.

### 16.1 Vocabulary

A **present** unit is visible to the kernel. A **connected** unit is the one
TCS serves. The device list holds every present supported unit. The
`Connected` state word describes the served unit, and the selected row marks
it; the two words are never used for each other.

### 16.2 Header

The header carries a state dot, two lines of text and the three top-right
controls.

- The first line is the state word: `Connected`, `Disconnected` or
  `Startup mismatch`.
- The second line is the identity while a unit is served: the model and, when
  the unit reports one, the serial, as `Fireface UCX (serial)`.
- The second line is the reason while nothing is served: starting, no device
  detected, the pending mismatch, or the failure.
- A post-write difference the server still reports is a third line in the
  warning colour.

`Connected` is shown only when TCS serves a unit and that unit is present. A
failed start or switch keeps its reason visible until TCS serves the requested
unit. A unit that loses presence moves the header to `Disconnected` with the
reason. The tray tooltip carries the same two lines.

### 16.3 Devices

The DEVICES section lists every present supported unit.

- With no present unit the section shows `No device detected`.
- Each row names the unit and its serial as `Fireface UCX (serial)`. The
  serial is the stable identity; the card index is not shown.
- One to three present units are radio rows inline in the card.
- Four or more present units sit in a bordered, scrollable listbox of fixed
  height. The card keeps one height regardless of the count.
- Selecting a present unit connects TCS to it. The last connected unit is
  remembered and is connected automatically when it is present.
- A present unit whose driver this build cannot serve is listed with a driver
  warning and cannot be selected. It is never silently hidden.
- A mock is never a present unit and never appears in this list.

### 16.4 Remote and mixer

Remote shows the listening endpoint and the connected client addresses, with a
copy action. Mixer GUI is a `Show TotalControl GUI` checkbox bound to the persisted
Show GUI preference (STATE-SPEC §7.3, default on). Checking it saves the choice on
and launches the GUI or shows the running one's window; unchecking saves the choice
off and hides the GUI window. The GUI window itself is the same
switch: closing or hiding the window from the GUI saves the choice
off, and showing it saves the choice on, so the checkbox follows the
window and the open/closed state persists across restarts. The choice governs visibility only: the same-host GUI
process runs for the server's lifetime on this host regardless of it. A launched GUI
is a pure client: it neither starts nor stops the server. A checkbox draws its box
before its label.

### 16.5 Top-right controls

The top-right controls are settings, pin and the action menu.

- The settings control toggles the settings windows. The first activation
  opens them; a second activation closes them. Activation sends `toggle` to
  the settings process.
- The pin keeps the popup open. An unpinned popup closes on focus loss or
  Escape.
- The action menu holds every action, so a host that never calls `Activate`
  still has the full surface.

### 16.6 Action menu

The action menu holds the device list, the settings entries, `Autostart
minimized`, `About` and `Quit`. `Autostart minimized` starts the tray minimized
at login. The menu has no inert rows: every row is an action, a checkable
choice, a submenu or the state line.

The menu does not carry Start, Stop or Rescan. The tray starts TCS once at
startup and on a unit selection; a TCS that exited stays stopped until the
user acts. The popup body's mixer checkbox launches, shows or hides the GUI window.

### 16.7 About

About is an active dialog above the popup, not a disabled menu row. It shows:

- the product name `TotalControl`;
- the distributed revision, with trailing `.0` removed: `0.1`, not `0.1.0`;
- the repository URL `https://github.com/jspx-projects/TotalControl` as a
  link that opens the session browser;
- a Close action.

Revisions are `0.1`, `0.2`, and so on, one per distributed RPM or DEB release.
The About dialog of the TotalControl GUI follows the same rule.

### 16.8 Popover layering

The menu and About are overlays above a dimming scrim.

- A click outside the card closes the open popover.
- A click inside the card reaches the card and does not close the popover.
- Escape dismisses one layer at a time: the menu first, then About, then the
  popup.
- One popover is open at a time. Opening the menu closes About, and opening
  About closes the menu.

### 16.9 Window placement

The popup is a normal window placed from the `Activate` icon coordinates. When
the session offers XWayland, the event loop runs on the X11 backend so KDE
honours those coordinates and the popup sits against the icon. A Wayland-only
session places the window itself; the popup does not use layer-shell.

A second launch claims the single instance, asks the first to toggle the popup
and exits. The single-instance socket is
`$XDG_RUNTIME_DIR/totalcontrol-server.sock`.

### 16.10 Settings windows

The GUI owns one settings window, a second window of the mixer process. It is
the single settings surface inside the GUI. It has
eight tabs in this order: Audio, OSC, MIDI, TotalControl, Remote,
Control Room, Channel Layout and ARC. The tabs sit at the top. The selected tab shares the page surface
and joins the page below it; an unselected tab is a slightly lightened tab face with an outline.
The window keeps the selected tab until the user chooses another. Every tab
edits the live GUI state and writes each change over the TCS link immediately.
The window has one size, calculated when it opens from every tab's measured
size at the dialog text size: as high as the tallest tab's measured content
(its tallest inner tab where it carries inner tabs) plus its chrome, and as
wide as the widest tab's measured content or the measured tab-strip width,
whichever is wider, so no page scrolls in normal use. The window is never
resized by the app afterwards: switching a tab, switching an inner tab and
changing the dialog text size leave its size untouched. The window
scrolls only when the user shrinks it below that size, or grows the dialog
text size past it.
The window is not modal: the mixer stays usable while it is open. The window
has an empty gray header band; the OS window title names it `TotalControl
Settings`, so the band repeats no title. The window's tab strip, band and
page padding follow the dialog text size, never the mixer zoom. The window's
resize, move, focus and close events belong to that window alone: they never
change the mixer window's size, position, focus or lifetime, and the mixer's
width and zoom laws read only the mixer window's size.

The settings doors open the window on their tab. The sidebar device card and
the folded-rail gear open Audio Config; the Control Room strip's settings cell
opens Control Room; each Options menu entry opens its own tab, `Channel
Layout` and `ARC` included; the tray
settings entry opens TotalControl; `Ctrl+,` opens TotalControl. The device
card, the folded-rail gear, the Control Room settings cell and `Ctrl+,` are
lit doors: each lights orange while the window stands on its tab. The device
card lights its border and its gear. Pressing a
lit door closes the window; pressing an unlit door while the window is open
on another tab brings its own tab up and leaves the window open; pressing
it while the window is closed opens the window on its tab. Bringing the
window up recreates it fresh on the door's tab at its previous position
and size, so it maps above the other windows. The replaced window closes.
An Options entry or the tray entry brings the open window up on its tab
instead of closing it.
`Escape` closes
the window after the main-window modals, and closing it leaves the mixer
running. The Audio tab needs a connected unit; the other tabs open
regardless, except that the Control Room tab exists only on a unit with a
Control Room surface. The tab strip lists one tab per page the served unit
offers, under the same capability law as the Control Room menu entry.

Three tabs carry their own inner tab strip in a second row directly under the top strip, with
a slight spacer between the two rows: MIDI carries its master block in the page-colour generic
area over the four controller pages (§1.4), Channel Layout carries Inputs,
Playbacks and Outputs (§1.4.2), and ARC carries the served
menu definition's tabs (§1.4.1). Selecting another top tab replaces the
whole page, inner strip included.
A page may carry a generic area on the page surface directly under the top strip, joined to the selected top tab, above its inner tab strip.
Options in the generic area are page-global; no inner tab's page carries them.
The dark backing stands behind the inner tab strip, extending a little above its tabs, and connects with the border around the page.

The Channel Layout tab shows the channel list beside the hide and colour
sections for the selected channel, separated by a thin vertical rule (§1.4.2).
The ARC tab renders the served menu definition generically:
the active inner tab's columns stand side by side, separated by thin
vertical rules, with the ARC USB bank rows above the columns on its tab
(§1.4.1).

The tray settings binary is a separate tabbed settings window launched by the
daemon popup. It edits TCS settings from the tray with no mixer window open.
The tray menu opens
its tabbed window from All Settings and one page in its own window from the
page entries. A page window has the page title in the window title, the page
and a Close action, with no tab strip. A page body does not repeat the tab
name; the tab strip or the window title names it. Every window shares one
settings document and one writer. The settings process listens on
`$XDG_RUNTIME_DIR/totaldaemon-settings.sock`, the compatibility name of the
settings binary. A second launch sends `show all`, `show <page>`, `toggle` or
`hide` to the running process and exits. The page names are `audio`, `osc`,
`midi`, `totalcontrol` and `remote`.

The tray settings tabs use one label column and one control column.
The label column is 140 px at scale 1. Text uses the
16 pt dialog tier at scale 1, and row spacing follows the TotalControl surface
each tab copies. An editable row's caption and value use the primary text
colour; a report-only row uses the secondary colour. The tabs follow the
corresponding TotalControl surfaces: the OSC tab carries the OSC page
settings, the MIDI tab carries that page's controller part, and the
TotalControl tab carries the TCS startup sync rows, the audio-performance
rows and read-only surround and VU reports.

A settings page that carries a menu definition
([`TOTALCONTROL-CLIENT-SPEC.md`](TOTALCONTROL-CLIENT-SPEC.md) §9.1) renders
from the definition alone.
The client holds no per-page control layout for such a page.
§16.11 owns the look of every element a definition can name.

The Audio tab carries the Audio Configuration page (§3.3). The left
column holds DEVICE SETTINGS, GLOBAL and AUDIO ENGINE. Its label stack is as
wide as its widest determining label, measured at the dialog text size; no
section heading and no fixed width sets it (§16.11.1).
A vertical rule separates it from DEVICE INFO and DIAGNOSTICS.
The right column reports facts: its labels stand in the first stack and its
values stand in the second stack, right-aligned at the column's right edge.
The right column is measured the same way as the left: its label stack is as
wide as its widest determining label across DEVICE INFO and DIAGNOSTICS, and
the column is that stack plus the spacing plus the widest value shown, or
the DIAGNOSTICS header row where that is wider. No fixed width and no
guessed value width sets it, and it never fills the window: no empty gap
stands between a right-column label and its value.
DEVICE INFO is
at the top of the right column and reports the model, serial, firmware, the
digital-input lock state, and the playback `State`, `Format` and `Channels`.
DIAGNOSTICS follows it and reports the delay, the ring fill and, when TCS
publishes them, the transport counters in Scheduling, This stream and Session
groups: underrun/overrun; max stall, USB, bad packets and feedback; and recover,
gaps, rate mismatch, pointer and events dropped. Max stall is red when it
exceeds the playable ring cushion. Reset rebaselines the counters to the
current reading. AUDIO ENGINE reports the detected path (PipeWire, JACK or
ALSA), the graph rate, the `Buffer` picker, `Latency out` and `Latency in`
(§13), period and ring buffer, the playing `Source`, its `Source rate`, and
the owning process. While a stream plays, `Graph rate` is the running PCM
rate. `Rate` is the desired/default rate; `Actual rate` is the rate the unit
is actually clocking (the PCM rate while a stream runs, else the device
readback). The
`Force graph to source rate` checkbox sits under the `Source` row, with the
tooltip `Only use this when the source is not a DAW.` It is editable while
PipeWire is present and no node conducts the rate. It is off by default. When
a conductor makes it inoperable it stays visible, keeps its checked state and
is grayed. It follows the source: it writes the source rate as the graph
default and applies a fallback force only while a running PCM stays at another
rate for 300 ms. The force is released on the next source-rate change, when the
source stops, when the checkbox is cleared, or when a conductor appears. The
`Buffer` picker is editable only while idle (no external owner and no running
stream). It lists driver-valid values from the stability minimum upward, with
512 frames as the default when nothing is stored. While idle a change lands
through the bounded transfer. While a stream runs the picker reports the
running buffer and a stored change applies at the next stream start. A
conductor's value or a source's own quantum overrules the TCS default while it
runs; under an external owner it is a read-only report. The actual rate sits
directly under the rate row. The device rows
follow the page's dynamics: the clock source is read-only while audio
runs; the rate row is an editable picker with no host stream and no rate
conductor, a grayed report while a stream or external owner sets the rate, and
a read-only report of the device rate under an external clock; the pitch row
is a white slider on the internal clock, inert while the running period has
not adopted the selected buffer, and a gray 0 % report under an external clock.
The profiles with `global_line_refs` (the UC and the five packed
settings-law profiles) add the
Line In, Line Out and Phones reference pickers at the bottom of DEVICE
SETTINGS. Below it, GLOBAL carries the Width slider and the host-side flags:
`AN 1>2` and `Input Link` are toggle buttons, and `EQ + D for record` is a
checkbox followed by its label. The `Optical` picker in DEVICE SETTINGS owns
the ADAT/S/PDIF choice; GLOBAL has no separate S/PDIF opt-out control.

AUDIO ENGINE also carries the host-performance and virtual-output rows, which
are host-audio controls rather than device-owned settings and stand whether or
not the graph runs. The `Keep the audio CPUs awake while streaming` checkbox
and the `Max sleep` row with `10 µs` and `0 µs` hold a kernel latency
constraint while the card streams and release it when the stream stops; the
checkbox tooltip reports when `/dev/cpu_dma_latency` is unavailable or denied.
The `Virtual 5.1 output` checkbox enables the virtual
surround playback output.

The settings window's Remote tab is the Remote settings editor (§1.4.3):
the Config rows and the user management rows. The tray settings binary's
Remote tab is report-only: it shows the endpoint, the port, the connected
client count and the user names with their rights, and writes nothing.

The settings window's TotalControl tab carries the BACKGROUND, DEVICE
HANDLING, VU METERS and SNAPSHOTS sections (§1.3) and the OVR full-scale
sample count. The VU release is GUI config and is edited by the GUI. The OVR
full-scale sample count is a TCS setting and is exposed in the settings
window because every client must observe the same OVR rule. The
audio-performance rows and the virtual-surround outputs are host-audio
options and stand in the Audio tab's AUDIO ENGINE section, not here.
The tray settings binary's TotalControl tab carries the TCS startup sync
rows instead.

The Control Room tab carries the Control Room settings editor: the talkback,
listenback, recall, dim and external-input rows, with a Default action that
resets them. It edits the GUI's Control Room preferences.

The tray reads the TCS state from the settings socket. The socket's `get`,
`set`, `switch` and pending-mismatch answers carry the Remote endpoint, the
connected client addresses and the pending startup question. A watcher
refreshes the devices and TCS every two seconds. The tray reports a pending
mismatch when TCS reports one. The GUI presents the mismatch dialogs.

### 16.11 Generic menu rendering

A menu definition renders in five levels
([`TOTALCONTROL-CLIENT-SPEC.md`](TOTALCONTROL-CLIENT-SPEC.md) §9.1.1).
Every menu dialog follows this section.
The tray settings window is the reference for the tab strip.
The ARC tab (§1.4.1) defines the standard settings style.

The standard settings style is one template.
Every settings page composes the template parts.
No settings page copies a template value locally.
The template values are global settings.
The template defines the card outline.
The template defines the header band.
The template defines the footer edge distance.
The template defines the dialog text size.
A new settings page uses the template parts as they stand.
A change to a template value changes every settings page.

An in-app modal dialog stands over a dimmed scrim. It is centered
horizontally and anchored with its top edge just below the top bar. The top
edge stays fixed while the content grows downward, so expanding a control
never shifts the text under the pointer. A dialog is only as wide as its
content requires at the dialog text size; it does not stretch to a fixed
width. A dialog taller than the space between the top bar and the window
bottom scrolls its body inside the card, and the card reserves the thin
scrollbar's width on the right so an appearing bar neither moves the content
nor overlays it.

- Level 1, tab: the tab strip is the tray settings tab strip.
  The header is a gray area on top.
  The dialog name stands centred in the header, horizontally and vertically.
  The dialog name stands in the normal font.
  The dialog name is two points larger than the dialog text size.
  The tab strip and the page stand on a dark backing.
  The dark backing forms a black border around the page.
  The black border reaches the card edges at the sides and the bottom.
  The gray surface stands only in the header.
  A very thin gray outline stands around the whole tabbed area.
  The outline is the settings window outline.
  In an in-app menu dialog the outline stands around the card.
  The body is inset by the outline width.
  The outline is visible on all four sides and around all four corners.
  In a separate settings window the dark window root is the backing.
  The window title names the settings surface there.
  The header band carries no name there, so the title never stands twice.
  In an in-app menu dialog the backing is the `tabbed_backing` style
  and the header band is the `menu_header` style.
  The dark backing defines the tabs.
  In an in-app menu dialog the Close action stands at the bottom right inside the page.
  The Close action stands the standard dialog edge distance from the right and bottom edges.
  The selected tab shares the page surface.
  The selected tab sits directly on the page below it.
  An unselected tab carries a slightly lightened tab face and a visible outline.
  The selected tab carries no press action.
  A single-page window shows no tab strip.
- Level 2, column: a settings page is a grid of columns and rows.
  Columns sit side by side.
  A settings page is one column; the Audio Config page is two (§16.10).
  Two columns are separated by a thin vertical rule, 1 px at scale 1.
  Columns lay out as left-aligned stacks (§16.11.1).
  A row is one cell of each stack at the same height.
- Level 3, section: the section title stands in the secondary text colour.
  The section title is set in uppercase at the dialog text size.
  A section title carries no rule line.
  The space above a section heading is 1.5 dialog-text line heights.
  The space below a section heading is 0.15 dialog-text line heights.
  The space below a heading is measured to the label of the row below it.
  The label stands at the top of its row when the row's element is taller.
  A section heading renders at the dialog text size.
  The multiples are with respect to the heading's point size.
  The larger space sits above the heading.
  The heading is visually identified with its section.
  The first heading in a column carries no space above it.
  The space after the dialog title already offsets the first heading.
  A page with one section carries no section heading when that heading
  would repeat the dialog title.
  An empty section title renders no heading and no offset.
  A section title that repeats the label of the section's only setting
  renders no heading.
  The setting label alone says it.
  A section title may carry a short tooltip.
  The tooltip carries the few words the title alone does not say.
  A subsection heading inside a section stands in the secondary text colour.
  A subsection heading stands in normal case, in italics, at two points
  above the dialog text size.
  The primary text colour stands only on user-editable or user-selectable
  content and its label. A heading never stands in the primary colour.
  The space above a subsection heading is half a line height.
  The first heading or subsection heading in a section carries no space above it.
  The space between rows inside a section is half a line height.
  The gap between two stacked rows depends only on their kinds.
  The first row of a column carries no space above it.
  The remaining gaps, in dialog-text line heights, are:

  | Above ↓ \ Below → | section heading | subsection heading | row or help line |
  |---|---:|---:|---:|
  | dialog title (heading) | 0 | 0 | 0 |
  | section heading | 1.5 | 0.15 | 0.15 |
  | subsection heading | 1.5 | 0.5 | 0.15 |
  | row or help line | 1.5 | 0.5 | 0.5 |

  The dialog title row reads: the first heading or row in a column carries
  no space above it. The header band and the page padding offset it.
  Descending one level (section to subsection, subsection to row) takes
  0.15 line heights. Ascending to a section heading takes 1.5.
  A heading gap is one gap, not the heading space plus a row space.
  A gap item adds its stated height above the item below it and takes no part in the matrix.
  All dialog spacing is a multiple of the dialog text size.
  The multiples are theme constants (`DIALOG_SECTION_GAP_EM`,
  `DIALOG_SECTION_BELOW_EM`, `DIALOG_SUBSECTION_GAP_EM`, `DIALOG_ROW_GAP_EM`).
- Level 4, setting: one row of stack cells.
  A user-editable or user-selectable field stands in the primary text colour.
  An information-only field stands in the secondary text colour.
  The secondary colour dims the field slightly.
  The field stays readable.
  The dimming marks the field as information-only.
  The cells centre vertically in the row.
  The row takes the height of its tallest cell.
  A stack label aligns with the text inside a listbox in the second stack.
  The label stands in the first stack.
  The primary element stands in the second stack.
  A peer element stands in the third stack.
  A peer element holds a value of its own.
  A peer element is settable on its own.
  An attached element hugs the primary element.
  An attached element acts on the primary element.
  An attached element labels the primary element.
  An attached element reads out the primary element.
  An attached element holds no value of its own.
  An attached element widens no stack.
  A `checkbox` row stands in the first stack.
  The box and its label stand together in the first stack.
  A checkbox row determines no stack start.
  A `button` element stands in the second stack.
  Its label stands on the control.
  A row tooltip stands on the first-stack label.
  A tooltip stands above its label text.
  A tooltip never stands above an interactive element.
  A listbox carries no tooltip.
  A checkbox row tooltip stands on the checkbox label.
  The checkbox label is the text after the box.
- Level 5, element payload: the choices, range, columns or actions the
  element renders.

#### 16.11.1 Stack layout, width and font

Each column lays its settings out as left-aligned stacks side by side.
The first stack carries the row labels.
The second stack carries the primary elements.
The third stack carries the peer elements.
An attached element stands after its primary element.
An attached element does not stand in a stack.
An `assignment_row` puts its label in the first stack.
Its command listbox stands in the second stack.
Its mode listbox stands in the third stack.
A `listbox` with `label_above` puts its label in the second stack,
above its listbox.
That label is left-aligned in the second stack.
A `listbox` with `span_label_stack` starts in the first stack.
It spans the first stack and the second stack.
Its right edge aligns with the right edge of the second stack.
With `label_above`, its label stands above it, starting in the first stack.
A side control (`action_button`, `action_buttons`, `action_checkbox`)
is an attached element.
It hugs the primary element of its row.
`action_buttons` stack vertically against the primary element.
A section of nothing but buttons renders one row of buttons.
That row is centred in the second stack.
A gap stands between neighbouring buttons in that row.

A stack is as wide as its widest entry.
A stack is no wider than that.
The first stack is as wide as its widest determining label.
A determining label belongs to a row with an element in the second stack.
A checkbox row determines no stack width.
A heading determines no stack width.
A full-width row determines no stack width.
All listboxes in one stack have the same width.
That width shows the longest entry among the stack's listboxes.
A wider non-listbox primary does not stretch the listboxes.
Entry widths are measured in the rendered font.
A listbox width is the widest entry in its stack plus one chrome constant.
The chrome constant is the left padding plus the handle zone plus the right padding.
The chrome constant is a multiple of the dialog text size.
`DIALOG_PICK_CHROME_EM` is the chrome constant in theme.
A listbox carries no minimum width beyond its chrome.
A listbox never fills the width of its stack.
A spanning listbox takes the width of its longest entry plus the chrome constant.
The open menu is the central menu card (§1.1), measured from its
widest entry. Its left edge stands at the field's left edge; when
its right edge would pass the window's right edge, it flips by the
field's width.
The selected entry is bold.
The selected entry carries no mark in front of it.
A listbox opens downward.
A listbox never opens upward.
Scrolling over a closed listbox changes its option without opening the menu.
Scrolling down steps to the next entry.
Scrolling up steps to the previous entry.
The step stops at the first and last entry.
The open menu scrolls inside itself instead.
The open menu extends to the window bottom edge.
The window bottom edge is the window's bottom edge.
It is not the bottom edge of a scroller the listbox stands in.
The open menu is not clipped by the dialog.
The open menu scrolls inside itself past the window bottom edge.
Every entry stays reachable by scrolling.
A gap stands between two stacks.
The gap is a multiple of the dialog text size.
`DIALOG_STACK_GAP_EM` is the stack gap in theme.
A spanning listbox owes the primary stack only
the width beyond the first stack and the gap.

The menu width comes from the definition.
The widest tab sets the width.
Every tab renders at that width.
Switching tabs never resizes the dialog.
Different menus may have different widths.
Nothing stands after the third stack.
The space above the footer is one dialog-text line height.
The footer space is separate from the row and section spaces.

Menu text uses the iced default font.
The default face is the bundled Noto Sans Condensed (Regular and Bold),
narrower than the standard font; Inter stays embedded as the shaping
fallback for glyphs the condensed faces do not carry.
The tray settings window uses the same font.
Menu text is the dialog text size.
The dialog text size is GUI config (STATE-SPEC §6).
The default dialog text size is 14 pt.
The dialog title is two points larger than the dialog text size.
Menu text does not scale with the mixer scale.
Spacing and padding inside a menu dialog do not scale with the mixer scale.
Spacing and padding inside a menu dialog scale with the dialog text size.

Every element renders as follows.

| Element | Look |
|---|---|
| `label` | Caption in the first stack. Value in the second stack, secondary colour. A fixed `text` stands in the second stack instead. |
| `checkbox` | §17.1: box before label, box and label together in the first stack. |
| `radio_group` | Label in the first stack. One radio per choice in a row in the second stack. The selected radio carries its mark (§17.1). |
| `listbox` | Label in the first stack, or above the listbox in the second stack with `label_above`. One dropdown in the second stack, or spanning the first two stacks with `span_label_stack`. The selected entry is bold. An unavailable choice renders its label plus `(unavailable)`. Side controls are attached elements and hug the listbox. |
| `button` | One button in the second stack. The label is centred on the button (§17.1). The button carries the listbox outline. |
| `text_edit` | Label in the first stack. One text field in the second stack. A `unit` stands after the field. |
| `slider` | Label in the first stack. The slider fills the second stack. Its numeric value is an attached element and hugs the slider. |
| `progress` | Label in the first stack. One read-only bar in the second stack. |
| `collection_editor` | One table in the second stack, one column per payload column. The selected row is marked. Add, Edit and Delete buttons stand below the table. Edit and Delete are greyed while no row is selected. |
| `assignment_row` | Label in the first stack. The command listbox in the second stack. The mode listbox in the third stack. |

A menu button carries the listbox outline.
The outline is visible before the button is pressed.
A greyed setting renders its label and control in the disabled colours.
A greyed setting accepts no gesture.
Its value stays visible.
A `requires` setting is greyed while its checkbox is unchecked.
The checkbox row itself never greys itself.

A collection editor page opens as a modal dialog over a dimmed scrim (§16.11).
The editor carries the standard dialog footer: one confirm action and
`Cancel`.
Confirm returns the record.
Cancel returns nothing.
The editor never writes a settings set itself (§9.1.3).

### 16.12 Mock isolation

A mock server is a command-line development aid. It runs only when the user
asks for it with `--core mock`. Its settings endpoint is
`$XDG_RUNTIME_DIR/totalcontrol/settings-mock.sock`, so a mock never owns the
hardware server's `settings.sock`. Every mock answer carries
`"simulated": true`. A mock is never listed as a present unit, and selecting a
real unit never connects the mock.

## 17. GUI design rules

These rules apply to every TotalControl surface: the tray popup, the settings
windows and the mixer GUI.

### 17.1 Controls and labels

- A checkbox draws its box before its label. A radio button draws its mark
  before its label.
- A checkbox outline is the disabled-text gray when it is unchecked or
  disabled, and the primary white only when it is checked and active. An
  unchecked active box and a grayed box look the same; the label still carries
  the enabled text colour when the box is active.
- A control is enabled only when its action has an effect. A row that cannot
  act is either absent or a report row in the secondary text colour; a menu
  never carries an inert action row.
- Every button centres its label or icon. Menu and listbox rows are the
  exception: their text is left aligned so a list reads as a table.
- A toggle states its current value positively: `Autostart minimized` with a
  check mark, not `Do not autostart`.
- Labels name the value or the action. Explanations belong in the manual and
  in a short tooltip when the effect is not obvious.

### 17.2 Overlays and dismissal

- A menu, popover or dialog is one layer above a dimming scrim.
- A click outside the card closes the layer. A click inside the card reaches
  the card.
- While a dialog is open, no press, release or wheel event reaches the page
  beneath it.
- Escape dismisses one layer at a time, innermost first.
- One layer is open at a time. Opening a layer closes its peer.
- An overlay never extends the window or pushes page content. It is drawn over
  the page.

### 17.3 Lists

- One to three items sit inline. Four or more items sit in a bordered,
  scrollable listbox of fixed height.
- A list keeps its height when an item appears or disappears.
- A present, supported device is never silently hidden. An unservable device
  is listed with its warning.
- A row selects one value. The selected row carries a mark, not only a colour.

### 17.4 Identity and versions

- The first line of a status header is the state word. The second line is the
  identity or the reason. The state and the identity are never fused into one
  phrase.
- The product name is `TotalControl` for the server and tray, and
  `TotalControl GUI` for the mixer. Together they are `TotalControl`.
- A distributed revision is `0.1`, `0.2`, and so on, one per RPM or DEB
  release. A display trims a trailing `.0`; the package version may keep the
  three-part form.

### 17.5 Menus

- A menu opens from the control that owns it and closes on a second
  activation of that control.
- A menu has no disabled filler. A heading that is not an action is a label,
  not a menu row.
- A checkable menu row shows a check mark for its current state.

## 18. Restricted client

A restricted client is a TotalControl GUI connected to TCS with
view-only rights or a submix scope
([`TOTALCONTROL-CLIENT-SPEC.md`](TOTALCONTROL-CLIENT-SPEC.md) §10).
The typical case is one musician at one headphone output.
A scope may name several submixes.

The mixer renders the full state.
Controls outside the scope are reports, not controls:

- a strip outside the scope draws its values in the secondary text colour;
- its fader, knob, buttons and panels accept no gesture;
- a Matrix cell outside the scope column accepts no gesture;
- the meter continues to move on every strip.

A scoped pair's strip is a normal strip:
its fader and balance are controls.
Cell writes into a scope submix are normal writes.
With view-only rights every strip is a report.

Headers and menus carry only what the rights allow:

- The device card names the user and the scope submixes, or `View only`.
- The `Workspace` submenu is absent.
- The `OPTIONS` menu carries no settings entries.
- The unit picker is absent.
- Audio Config is absent.

A refused write shows the notice toast with the TCS refusal reason.
A restricted client presents no dialog.
The startup mismatch is never presented to a restricted client.
The selected submix is this client's own view.
Another client may show another submix at the same time.
