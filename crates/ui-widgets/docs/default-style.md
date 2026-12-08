# Built-in Control Style

Status: accepted design baseline; the token sheet and first control rules are
implemented (2026-12-05).

This document defines the default visual language of `ui_widgets::control`.
It is the framework's neutral baseline, not a design-system implementation.
MD3, Fluent and Glass are archived reference implementations and are not part
of this contract.

## Scope

The T1/T2 and B1 sources and sheets pass release check and build of
`ui-widgets` and `ui-picker`, including examples. Earlier source-only wording
in those sections describes the initial implementation stage; visual and
native-interaction acceptance remain **Unverified**. Routine compilation and
deterministic checks are allowed; interaction-dependent acceptance is manual.

- Applies to the retained generic control kit and its acceptance demo.
- Does not define a theme editor or a runtime design-system switcher.
- Does not make the crate depend on `Style`, `StyleKit`, `pack_of`, a palette
  or a design-system enum.
- An application may replace every visual token through CSS. The baseline
  exists so an application that says nothing still gets a coherent desktop UI.

## Design intent

The default style is **Quiet Instrument**: content first, low chrome, compact
desktop geometry, one cool accent, and typography from the host platform.
Controls should read as tools around the content, not as a visual theme that
competes with it.

The visual target is closer to a restrained desktop utility than to a web
marketing page. It deliberately avoids the expressive shapes, tonal surfaces
and motion language of MD3; the acrylic and reveal effects of Fluent; and the
refraction of Glass.

## Principles

1. **Content wins.** Backgrounds and borders stay quiet; accent is reserved for
   primary actions, selection and focus.
2. **Platform-native text.** The crate ships no default UI font and sets no
   default font stack. The host resolves the platform UI face.
3. **Compact by default.** A 32 px control is the baseline; 28 px and 36 px are
   explicit density variants.
4. **Flat by default.** Borders and small surface changes communicate state.
   Shadows belong to elevated overlays, not ordinary cards and inputs.
5. **One accent.** A cool cobalt accent is the only default brand-like colour.
   Applications override it rather than adding a second default accent.
6. **CSS owns appearance.** Controls publish structure, roles and part classes;
   the default sheet owns colour, radius, spacing and duration.
7. **Light and dark are peers.** Dark mode is a resolved token set, not an
   inverted bitmap of the light theme.
8. **Motion is brief and optional.** No default spring, ripple, scale or
   parallax. Reduced motion turns decorative durations off.

## Font policy

- `ui-widgets` does not bundle a default UI font.
- It does not set `font-family` to Inter, SF Pro, Segoe UI, Noto Sans or any
  other named UI family by default.
- Hosts resolve the platform's default UI face. Applications may register or
  prefer families through the host options; that is an application decision,
  not a control-kit default.
- Most control boxes use fixed heights, padding and line heights. Text fields
  use a minimum height plus content insets so larger inherited text can grow.
- The glyph used by `Icon` is separate from the UI text face. Icon assets are
  not a default UI font and do not justify a new crate.
- Inter remains available as an application choice, but it is not the built-in
  default.

## Token contract

The default sheet exposes one `--ui-*` token family. Controls and applications
use these names; the token values are replaced, not the selectors.

### Colour

| Token | Light | Dark |
| --- | --- | --- |
| `--ui-canvas` | `#F4F4F2` | `#141416` |
| `--ui-surface` | `#FFFFFF` | `#1C1C1F` |
| `--ui-surface-muted` | `#FAFAF9` | `#232327` |
| `--ui-border` | `#D9D9D4` | `#34343A` |
| `--ui-border-strong` | `#B9B9B3` | `#4A4A52` |
| `--ui-text` | `#1B1B1F` | `#F2F2F0` |
| `--ui-text-muted` | `#5C5F66` | `#A3A3AB` |
| `--ui-text-faint` | `#8B8D94` | `#73737C` |
| `--ui-accent` | `#315CD8` | `#7C9AFF` |
| `--ui-accent-hover` | `#284FBF` | `#91AAFF` |
| `--ui-accent-pressed` | `#2143A3` | `#6786EE` |
| `--ui-accent-soft` | `#E7EBFA` | `#253048` |
| `--ui-accent-soft-hover` | `#DDE4F8` | `#2D3C5C` |
| `--ui-on-accent` | `#FFFFFF` | `#101113` |
| `--ui-danger` | `#C33A3A` | `#FF7A7A` |
| `--ui-warning` | `#9A5B00` | `#E0A34A` |
| `--ui-success` | `#1F7A4D` | `#6FCF97` |
| `--ui-focus` | `#315CD8` | `#7C9AFF` |
| `--ui-selection` | accent at 12% | accent at 18% |

Body text targets WCAG AA contrast. The focus ring targets at least 3:1
against adjacent surfaces. Colour is never the only carrier of a state.

### Typography

| Role | Size / line height | Weight |
| --- | --- | --- |
| Body | 13 / 20 px | 400 |
| Label | 12 / 16 px | 500 |
| Caption | 11 / 16 px | 400 |
| Section title | 16 / 24 px | 600 |
| Page title | 24 / 32 px | 600 |
| Monospace | 12 / 18 px | 400 |

The UI face is inherited from the host. Counters, timestamps and numeric
sliders use tabular numerals where the host face provides them.

### Geometry

| Token | Value |
| --- | --- |
| Spacing scale | `4, 8, 12, 16, 24, 32` px |
| Control radius | 8 px |
| Small/chip radius | 6 px |
| Panel radius | 12 px |
| Dialog radius | 16 px |
| Border | 1 px |
| Focus ring | 2 px, 2 px offset |
| Control height | 32 px |
| Compact control | 28 px |
| Comfortable control | 36 px |
| Icon sizes | 16 and 20 px |
| Button icon | 18 px |

The sheet also exposes the geometry and type names it consumes:
`--ui-radius-control`, `--ui-radius-small`, `--ui-radius-panel`,
`--ui-radius-dialog`, `--ui-control-height`, `--ui-compact-height`,
`--ui-comfortable-height`, `--ui-font-size-body`, `--ui-font-size-label` and
`--ui-line-height-body`.

### Motion

| Interaction | Duration |
| --- | --- |
| Hover tint | 120 ms ease-out |
| Press | 80 ms ease-out |
| Popover enter/leave | 160 ms ease-out |
| Dialog enter/leave | 180 ms ease-out |
| Disclosure height/opacity and disclosure/select chevrons | 180 ms ease-out |
| Focus ring | immediate |

`prefers-reduced-motion: reduce` sets decorative durations to zero. Selection,
value and layout updates remain immediate and truthful.

## Component defaults

### Buttons and pressable regions

- Variants: `filled`, `tonal`, `outlined`, `ghost`.
- `filled` uses the accent; `tonal` uses an accent-tinted surface; `outlined`
  uses a border and transparent fill; `ghost` is transparent until hover.
- Default height is 32 px, horizontal padding 12 px, gap 6 px.
- Hover and press change surface and border, not scale.
- Disabled uses reduced contrast and no pointer affordance.
- Focus uses the shared focus ring.
- IconButton uses a square `--ui-control-height` box with zero padding and
  centered caller content. Its accessible name is independent of that content.
- ToggleButton paints persistent checked through `:checked`; transient
  keyboard or pointer press uses `:active`. Expanded remains a semantic fact.

The IconButton/ToggleButton A-batch rules and picker overrides are
**Unverified**: source readback only, without compilation or graphical
acceptance. Picker composes this sheet first and its own unlayered rules last;
no control installs a provider or font.

### Text fields

`TextArea` uses the same `ui-text-field` chrome and adds `ui-text-area` to
one core multiline input. Its minimum height is 96 px, overridable through
`--ui-text-area-min-height`; font and line metrics still inherit. The editor
owns wrapping and its internal viewport, with no extra Scroll or text model.
It does not automatically grow or expose native resize handles.

Release checks/builds and existing input mechanism fixtures pass. Native
editing and visual acceptance remain **Unverified**.

- `TextField` adds `ui-text-field` to one core editable node. It adds no
  container; ids, references and focus still target the editor.
- Minimum height 32 px, padding 5 px vertically and 10 px horizontally, 1 px
  border, 8 px radius. Explicit compact layouts override the minimum as well
  as the height and padding.
- Surface follows `--ui-surface`; placeholder uses `--ui-text-muted`.
- Focus uses an accent border; keyboard-visible focus adds the shared ring.
- Disabled uses reduced opacity and the default cursor. Read-only keeps its
  selectable text and uses the muted surface through `:read-only`.
- Font family, size and line metrics inherit. A raw `ui_core::TextInput`
  receives none of the `ui-text-field` chrome, even under the baseline sheet.

Custom field compositions use the atomic input directly and style their own
container. Inline text editing uses the same atom with matching display
typography and box insets. Neither layer infers a label from a placeholder.

The wrapper stores a single core input declaration and adds no editing or focus
observers. `:read-only` and `:read-write` come from the engine's effective
editability; the visual layer only consumes them. Native input and visual
acceptance remain **Unverified**.

### Field composition

Release compilation and mount-safe focus checks pass; native and visual
acceptance remain **Unverified**. `Field` adds an outer `ui-field` column
with a 4 px gap, a `ui-field-label`, and optional `ui-field-error` and
`ui-field-description` parts. Text parts use the inherited face, 12 px label
size and 16 px line height. Description uses muted text; error uses
`--ui-danger`.

The outer field carries `required` and `invalid` classes. The real primary
control receives the corresponding semantic facts; required alone supplies
no automatic validation or marker. `TextField:invalid` uses a danger border
while retaining its keyboard focus ring. Picker raw inputs use an inset error
shadow so their focus outline remains independent. No `:valid` or automatic
success styling is supplied.

The primary input retains its own geometry and style. The label is clickable
for focus but is not a button or an additional Tab stop. All labels, hints
and error strings are localized by the caller.

### Dialogs

B1 is **Unverified**: source readback only, without compilation or visual
acceptance. The centered popup's actual root carries `ui-dialog`, with 20 px
padding, 16 px gap, 280 px minimum width, a token dialog radius and a neutral
surface/border. Its column flow comes from the engine popup root, not a second
layout model or unsupported CSS display property.

`ui-dialog-title` uses 16 px medium text. `ui-dialog-body` permits shrinkage;
caller content owns scrolling. Optional `ui-dialog-actions` aligns caller
actions at the trailing edge with an 8 px gap. Title and actions accept named
content slots. Picker overrides the panel to its established 360 px minimum,
16 px padding, 12 px gap and existing surface tokens.

No colour or visual variant implies an Enter action. Focus rings belong to
the actual focused controls, and modality/restoration remain engine policies.

### Switches, checkboxes, radios and sliders

`Radio` uses a 16 px circular indicator and an 8 px CSS dot. Checked state
reveals the dot; hover, focus-visible and disabled use the shared tokens.
`RadioGroup` supplies a 10 px gap, with one selected key and one Tab entry.
Gallery's Actions & navigation page includes rejected requests, disabled and
read-only states, item reordering and an empty selection. Native interaction
and geometry are pending manual acceptance.

Single-value option controls use `.ui-list-box`, `.ui-list-box-option`,
`.ui-select` and `.ui-select-popup`. Selected background and active navigation
outline are distinct. Options inherit the system font and shared spacing,
surface, focus and disabled tokens. Gallery's Actions & navigation page binds
ListBox and Select to one value and exposes read-only, disabled and
selection-follows-focus states. Combobox uses `.ui-combobox` on its actual
TextInput, shares `.ui-text-field` chrome and reuses the option and popup
classes. The editing page demonstrates owner-filtered suggestions, accepted
labels, rejected proposals, read-only and disabled states. Query text and the
selected value remain independent. Multi-select and virtual option lists
remain planned; native acceptance is pending for these new controls.

- Track and border are neutral; active fill, checked fill and thumb use the
  accent.
- Switch track is 36×20 px with a 16 px thumb at rest.
- Checkbox and radio are 16×16 px.
- Slider track is 4 px high, with a 14 px thumb; the filled span uses accent.
- All four controls use the same focus ring and disabled contrast.
- Drag position is a CSS custom property, never a regenerated stylesheet.

### Tabs and segmented controls

- Tabs use a 2 px accent underline; the label uses body/label typography.
- Segmented controls use a muted track with a raised selected surface.
- Selected text uses `--ui-text`; unselected text uses `--ui-text-muted`.

### Navigation

- Link uses accent text, accent hover/pressed states, a shared focus ring and
  disabled contrast. It inherits font metrics and adds no field or button
  padding. Its text part is `ui-link-label`; ancestors in Breadcrumb and the
  Picker path trail reuse this control.
- A tab is 32 px high with 12 px horizontal padding; the selected underline is
  an explicit `.indicator` part so appearance needs no per-item geometry in
  Rust.
- A navigation rail groups destinations under small muted headings. Rows use
  the same 8 px radius and 120 ms surface transition as other activatable
  regions; the selected row uses `--ui-accent-soft` and `--ui-accent`.
  `NavRailEntry` exposes the same `ui-nav-item` baseline independently of the
  rail, with `ui-nav-label` / `label` text and leading/trailing content slots.
  Picker overrides its dimensions and caption style in the application sheet.
- A breadcrumb uses label typography, a faint separator and an accent-tinted
  link state. The last item is the current location and has no pointer
  affordance.
- All three controls use the shared focus ring and disabled contrast.

### Surfaces, popovers and dialogs

- Cards and rows use borders or a one-step surface change; no default shadow.
- Popover uses surface, 1 px border, 12 px radius and one soft shadow.
- Dialog uses surface, 1 px border, 16 px radius and a stronger soft shadow.
- Scrims use a neutral black at low opacity; they do not tint the content accent.

### Lists, scroll containers and scrollbars

- List rows are 32 px by default; hover uses `--ui-surface-muted`; selected rows
  use `--ui-selection`.
- Scrollbars are 6 px thin by default; the thumb is a neutral translucent ink
  and becomes more opaque on hover.
- The scroll container owns clipping and offset; the bar is an overlay beside
  it, never a child translated with the content.

## Iconography

- Default icon language: Tabler outline.
- Sizes: 16 px for inline/caption marks, 20 px for buttons and navigation,
  18 px for a button's leading icon.
- The default ink is `--ui-text`; active or selected marks use `--ui-accent`.
- Filled icons are a state choice, not a second default family.
- `Icon` stays font-agnostic. A future Tabler asset and codepoint map live in
  shared assets or behind a generic-kit feature; no icon-only crate is added.

## Theming and override contract

- The compiled sheet is available as `ui_widgets::control::style::sheet()`.
  Compose it before the application's own sheet, and put
  `ui_widgets::control::style::ROOT_CLASS` (`ui-root`) on the element that
  hosts the provider. Controls never install nested providers.
- `style::provider()` installs exactly the baseline for a subtree;
  `style::style_env()` returns the same environment. An application that already
  owns a `StyleEnv` should compose `style::sheet()` into it so the application
  rules stay in the same environment and win by source order.
- The sheet uses CSS layers in the order `base`, `components`, `app`,
  `accessibility`. Application rules in `app` override component appearance;
  `accessibility` retains the reduced-motion policy.
- An application may override any `--ui-*` token on a root or subtree.
- Part class names and documented custom properties are public contract;
  changing them is a breaking change.
- There is no `Style`, `StyleKit` or palette parameter in the generic kit.
- The default light/dark token blocks are selected by the host's existing
  theme mechanism. This phase does not add a theme editor or a second theme
  runtime.

## Archived style families

MD3, Fluent and Glass are frozen as reference/experimental implementations:

- no new generic-kit wiring;
- no new CSS recipes for them in this phase;
- they remain in the tree until their independent-project extraction;
- the new acceptance surface uses the Quiet Instrument baseline only.

## Accessibility and acceptance

The first acceptance pass checks:

- light and dark token sets;
- keyboard focus, hover, pressed and disabled states;
- long labels, CJK text and mixed-script text;
- 100%, 150% and 200% display scaling;
- reduced motion;
- icon alignment with system fonts of different metrics.

The user performs final visual acceptance. Mechanism tests may cover focus,
disabled routing, value transport and CSS invalidation; they do not pin every
control's appearance.

The in-crate acceptance surface is `crates/ui-widgets/examples/gallery`, built
only from `ui_widgets::control` and this sheet. Its shell uses the kit's own
`NavRail`, `Breadcrumb` and `Tabs`. The small controls page isolates individual
states; the additional pages compose editing, menu, overlay and feedback
controls in application-like flows. Those pages define acceptance from the
generic contract, independently of any one consumer. A consumer integrates
them only after manual Gallery acceptance and its follow-up refinements.

## Implementation order

1. Add the token/sheet skeleton and the system-font policy. **Done**: the
   compiled sheet, `ui-root` token block, `sheet`/`styles`/`provider` entry
   points and the Button, Pressable, Checkbox, Switch, Slider, Tabs,
   Breadcrumb and NavRail rules exist.
2. Implement text fields, then finish the remaining value controls.
3. Add the generic Switch and Slider behaviours needed for a complete CSS
   implementation.
4. Add scroll, popover, dialog and menu surfaces.
5. Build the full built-in control acceptance page and run user visual
   acceptance.
6. Archive the style-family crates and remove the remaining `Style`/`StyleKit`
   paths after their consumers move.

## Non-goals

- Reimplementing MD3, Fluent or Glass under a new name.
- Shipping a bundled default UI font.
- Adding a theme editor, design-system switcher or palette runtime.
- Ripple, refraction, acrylic or expressive shape morphing in the default kit.
- Making every control visually identical across platforms; the platform's
  font metrics and rasterisation remain platform-native.

## Static content and status surfaces

Card uses `ui-card`, `ui-card-header`, `ui-card-body` and `ui-card-footer`.
The surface has a neutral one-pixel border, panel radius and 16px padding;
sections have 12px gaps. It adds no hover response, focus stop, truncation or
implicit click action. Header and footer contents remain caller-owned.

Badge uses `ui-badge` for a short localized text label, with 20px minimum
height, compact padding and the label typography token. It does not infer a
live region or format numeric thresholds. Neutral, information, success,
warning and danger classes set the local `--ui-status-color` from shared
tokens; applications may replace that property in their own sheet.

Callout uses `ui-callout`, `ui-callout-icon`, `ui-callout-content`,
`ui-callout-title`, `ui-callout-body` and `ui-callout-actions`. Its neutral
surface keeps ordinary text contrast; the border and optional icon carry
the status colour. Title and body convey meaning without colour. The root is
a named group, not an automatic announcement. Only supplied action controls
take focus, and the owner decides whether to dismiss or update the message.

The current CSS subset has no `flex-wrap` or per-side border shorthand.
These controls use supported ordinary rows and a uniform border; callers
provide narrow-layout action composition. Do not add a Rust painter or assume
unsupported browser CSS to implement a visual variation.

Manual Gallery acceptance on the Feedback page covers light/dark tones,
Chinese and English text, long descriptions, a narrow viewport, optional slots,
action activation and Tab order. Static containers must not become extra Tab
stops. These are design checks rather than scene regression assertions.

## Menu and separator baseline

`MenuSurface` exposes `ui-menu` on the vertical scroll root and `ui-menu-list`
on its content column. The latter owns 4px padding and 2px row gaps. Menu
sessions use `Menu`, which delegates available-space constraints, focus and
flyout placement to `Popup::menu`. `ui-menu-popup` marks each level;
`ui-menu-command:selected`
projects its active row. `ui-menu-strip` groups compact peer actions.

An explicitly fixed-row Menu uses a lazy scroll surface with the same `ui-menu`
class. Its `ui-menu-fixed-entry` rows have single-line labels. The configured
row height, gap and padding own geometry instead of `ui-menu-list`; keep custom
row styles within that height. Large directory menus should mount viewport
rows and the active command rather than all clipped commands. Complex menus
retain ordinary content layout.

Select, editable Combobox suggestions, menu levels and anchored form popups
keep a scrollable body when available height is insufficient. The popup stays
attached to its trigger, may flip to a roomier side and respects its presenting
surface's boundary. Content retains its full extent; wheel input and keyboard
reveal use the same scroller. Padding belongs to the scrolled content, and
rounded clipping belongs to the surface. Verify these design choices manually
in Gallery, including short windows and nested menus; do not freeze control
composition or pixel positions in scene regression tests.

`MenuEntry` exposes `ui-menu-entry`, `ui-menu-content`, `ui-menu-label`,
`ui-menu-reason`, `ui-menu-shortcut`, `ui-menu-mark`, `ui-menu-arrow` and
`ui-menu-icon`. The root gains `compact` for icon-over-label cells; a default
label gains `default`; disabled supporting text adds `with-reason` to the row
with a 44px minimum height. Hover, selected, press, focus-visible and disabled
appearances come from the sheet. Leading and trailing slots replace their
default parts.
The font family remains inherited except for an explicitly supplied icon.
`MenuItem::with_icon` supplies the ordinary leading icon; compact entries
place the icon above their label and share available strip width.
`MenuButton` adds `ui-menu-button` to its actual Button root; its `CONTENT`
slot supplies custom visible content without removing the accessible label.

`Divider` exposes `ui-divider` and optional `vertical`; its rule is 1px along
the separating axis. The container supplies the other extent. These additions
are compiled and integrated into Picker; visual and native input acceptance
remains **Unverified**.

## Passive tooltip baseline

`Tooltip` exposes `ui-tooltip` on its actual passive popup root. The baseline
uses the surface/text/border tokens, 6px small radius, 4px vertical and 8px
horizontal padding, and label-size inherited typography. It supplies no font
family, fixed width, trigger timer or animation. The caller constrains wrapping
content and provides localized text; the engine owns passive input policy.
Picker restyles this root with `picker-tooltip` after the baseline sheet.

## Determinate progress and empty content

`ProgressBar` exposes `ui-progress-bar` and `ui-progress-fill`. The root
publishes `--ui-progress` as a percentage; the sheet supplies a 4px rail,
2px radius, border-token track and accent-token fill. No animation or worker
clock runs inside this control. Its name and numeric semantic range are
independent of the visual custom property. The caller supplies layout width.

`EmptyState` exposes `ui-empty-state`, `ui-empty-title`,
`ui-empty-description`, `ui-empty-icon` and `ui-empty-actions`. The baseline
centres a column with 16px padding and 8px gaps. Body and label typography
inherit the host face. All messages, actions and state transitions come from
the owner; the control has no default English text or automatic live region.

## Segmented and disclosure baseline

Segmented adds `ui-segmented` to the actual RadioGroup and `ui-segment`
to each radio. The baseline uses a padded, rounded shared surface and a
compact selected segment; it does not draw radio dots. Hover, active, checked,
keyboard-active and disabled states reuse the shared tokens. The input and
focus rules remain RadioGroup's. No selection indicator animation runs in Rust.
Icon-only segments keep their localized accessible names and use a compact
minimum width. Gallery's system/light/dark selector uses this form, with a
selected-mode caption beneath it. Its sidebar footer stays outside navigation
scrolling and uses the shared Switch for motion. Reduced-motion media disables
all default-sheet transitions, including those already in progress. The
`accessibility` layer follows `app` so component selector specificity cannot
override the reduced-motion rule.

Collapsible uses `ui-collapsible`, `ui-collapsible-trigger`,
`ui-disclosure-indicator` and `ui-collapsible-content`. Trigger and content
carry `expanded` or `collapsed`. The trigger is an ordinary Button with a
shared Icon chevron, rotated from zero to 90 degrees around its centre over
180ms ease-out. Select uses its down chevron from zero to 180 degrees on the
same transform channel. The inner `ui-collapsible-body` owns 12px padding
and 8px gaps, and does not shrink. The outer clipped content viewport moves
between zero and auto height plus opacity over 180ms ease-out using
`interpolate-size: allow-keywords`. It remains mounted when collapsed, with
input gated. Reduced-motion media rules disable these transitions. Accordion
adds `ui-accordion` and `ui-accordion-heading`; each section uses Collapsible.
The sheet inherits typography and supplies no font family or Rust painter.

Manual Gallery acceptance covers Segmented on Actions and both Accordion
modes plus Collapsible on Disclosure. Check keyboard entry/exit, disabled
skipping, controlled rejection, long labels, narrow layout, light/dark states,
content text editing, retained owner values and focus after content-origin
closure. Pixel positions and UI composition are not regression assertions.

## Resizable pane baseline

`SplitView` exposes `ui-split-view`, optional `vertical`, `ui-split-pane`
with `primary`/`secondary`, `ui-split-handle` and `ui-split-grip`. The root
publishes `--ui-split-primary` and `--ui-split-secondary` as complementary
flex shares. Zero minimum extents and clipped panes allow content to shrink;
callers place Scroll inside panes where content needs to remain reachable.

The handle occupies 10px on the resize axis, with a centred 2px by 28px grip.
Stacked panes exchange those dimensions. Hover, active and keyboard focus use
the accent-soft token; focus adds an inset focus-token ring. Read-only and
disabled handles use the ordinary cursor and reduced opacity. The separator
does not animate pointer geometry or add a Rust timer. Typography inherits
from the host and pane content stays mounted during resizing.

Gallery Layout acceptance covers both orientations, continuous drag through
rebuilds, Escape restoration, Home/End and Enter, content editing/scrolling,
controlled rejection, disabled/read-only content access, narrow windows and
light/dark focus contrast. No control-scene appearance test pins these values.


## Event implementation refresh

Standard action, navigation, menu and close callbacks use explicit mounted
EventHandler properties. Changing a capture refreshes the implementation at
successful build commit; it does not alone require the receiving control view
to execute. Callback presence, disabled/read-only state, displayed values,
identity, slots and children still participate in reuse decisions.

Controlled value bindings apply the same rule to requests. Bound and controlled
variants remain distinct, and the owner retains the only write authority.
IconButton and Segmented qualify the nested Button and RadioGroup event fields;
Menu rows use their existing item keys. Dialog and Tooltip use the popup event
entry. Constructors and event setters keep their closure signatures.

The engine contract and CPU mechanism evidence live in
`docs/src/engine/templates.md`, under Mounted event properties. The Gallery
still requires manual activation, keyboard, menu dismissal and splitter checks.
TextInput notifications and synchronous edit filters keep their existing
conservative comparison until their separate protocol review.
