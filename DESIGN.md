---
version: 0.1.0
name: "Workbench Design System"
description: "Workbench Design System is a restrained, dense design system for the Agents Hub Workbench, a macOS native developer tool. This is the Light theme; the Dark theme uses the same token names with different values and lives at /DESIGN.dark.md."

colors:
  # ── Background surfaces ──
  background-100: "#ffffff"
  background-200: "#f6f7f9"
  background-300: "#eef0f3"

  # ── Gray (solid — text and opaque fills) ──
  gray-100: "#f1f3f5"
  gray-200: "#e8ebef"
  gray-300: "#dfe4eb"
  gray-400: "#dee2e8"
  gray-500: "#ccd1d9"
  gray-600: "#aeb5c0"
  gray-700: "#7a838f"
  gray-800: "#656f7b"
  gray-900: "#56616f"
  gray-1000: "#1e2632"

  # ── Gray alpha (translucent borders and shadows) ──
  gray-alpha-400: "#18213218"
  # LEVEL2_PLACEHOLDER: gray-alpha-100..600 — the prototype declares only the one step it uses; add the rest when the UI needs layered overlays.

  # ── Accent — Blue (primary action, selection, focus) ──
  blue-100: "#e6effe"
  blue-400: "#99bbf6"
  blue-700: "#205dbb"
  blue-800: "#174e9f"
  blue-900: "#174f9f"
  blue-1000: "#ffffff"

  # ── Accent — Green (ready) ──
  green-100: "#e4f5eb"
  green-900: "#176441"

  # ── Accent — Amber (warning) ──
  amber-100: "#fff1d9"
  amber-900: "#845300"

  # ── Accent — Red (error, probe failed) ──
  red-100: "#fcebea"
  red-900: "#a83031"

  # LEVEL2_PLACEHOLDER: red-700 and amber-700 solid fills, and teal / purple / pink scales — not present in the prototype; derive from a prototype change, never by hand.
  # LEVEL3_PLACEHOLDER: wide-gamut P3 equivalents (`*-p3`) in oklch() — add only for Display P3 targets.

typography:
  copy-13:
    fontFamily: "-apple-system, BlinkMacSystemFont, 'Segoe UI', system-ui, sans-serif"
    fontSize: 13px
    fontWeight: 400
    lineHeight: 1.45
    letterSpacing: 0
  heading-20:
    fontFamily: "-apple-system, BlinkMacSystemFont, 'Segoe UI', system-ui, sans-serif"
    fontSize: 20px
    fontWeight: 600
    lineHeight: 1.45
    letterSpacing: -0.025em
  # LEVEL2_PLACEHOLDER: a third heading level — the prototype uses two; add one only when a view needs it.
  heading-15:
    fontFamily: "-apple-system, BlinkMacSystemFont, 'Segoe UI', system-ui, sans-serif"
    fontSize: 15px
    fontWeight: 600
    lineHeight: 1.45
    letterSpacing: -0.015em
  label-12:
    fontFamily: "-apple-system, BlinkMacSystemFont, 'Segoe UI', system-ui, sans-serif"
    fontSize: 12px
    fontWeight: 400
    lineHeight: 1.45
    letterSpacing: 0
  button-13:
    fontFamily: "-apple-system, BlinkMacSystemFont, 'Segoe UI', system-ui, sans-serif"
    fontSize: 13px
    fontWeight: 500
    lineHeight: 1.45
    letterSpacing: 0
  label-12-mono:
    fontFamily: "ui-monospace, 'SF Mono', Menlo, monospace"
    fontSize: 12px
    fontWeight: 400
    lineHeight: 1.5
    letterSpacing: 0

spacing:
  base: 4px
  2: 8px
  3: 12px
  4: 16px
  6: 24px
  # LEVEL2_PLACEHOLDER: 32px / 40px / 64px / 96px steps — the prototype composes these from the steps above (for example 20px header padding as 16 + 4); declare them when a view needs a single step.

rounded:
  sm: 4px
  md: 6px
  lg: 8px
  # LEVEL2_PLACEHOLDER: full — the prototype draws its status dot with 50%; declare `full` when a pill or avatar lands.

components:
  button-primary:
    backgroundColor: "{colors.blue-700}"
    textColor: "{colors.blue-1000}"
    typography: "{typography.button-13}"
    rounded: "{rounded.md}"
    padding: "4px 12px"
    height: 32px
  button-secondary:
    backgroundColor: "{colors.background-100}"
    textColor: "{colors.gray-1000}"
    typography: "{typography.button-13}"
    rounded: "{rounded.md}"
    padding: "4px 12px"
    height: 32px
    borderColor: "{colors.gray-500}"
  button-flat:
    backgroundColor: "transparent"
    textColor: "{colors.gray-1000}"
    typography: "{typography.button-13}"
    rounded: "{rounded.md}"
    padding: "4px 8px"
    height: 32px
  button-small:
    backgroundColor: "transparent"
    textColor: "{colors.gray-900}"
    typography: "{typography.label-12}"
    rounded: "{rounded.lg}"
    padding: "2px 12px"
    height: 26px
  input:
    backgroundColor: "{colors.background-100}"
    textColor: "{colors.gray-1000}"
    typography: "{typography.copy-13}"
    rounded: "{rounded.md}"
    padding: "8px 12px"
    height: 36px
    borderColor: "{colors.gray-500}"
  select:
    backgroundColor: "{colors.background-100}"
    textColor: "{colors.gray-1000}"
    typography: "{typography.button-13}"
    rounded: "{rounded.md}"
    padding: "4px 8px"
    height: 32px
    borderColor: "{colors.gray-500}"
  segment:
    backgroundColor: "{colors.gray-200}"
    textColor: "{colors.gray-900}"
    typography: "{typography.label-12}"
    rounded: "{rounded.lg}"
    padding: 3px
  tag:
    backgroundColor: "{colors.gray-100}"
    textColor: "{colors.gray-900}"
    typography: "{typography.label-12}"
    rounded: "{rounded.sm}"
    padding: "2px 6px"
  kbd:
    backgroundColor: "{colors.background-100}"
    textColor: "{colors.gray-1000}"
    typography: "{typography.label-12-mono}"
    rounded: "{rounded.sm}"
    padding: "0 4px"
    borderColor: "{colors.gray-400}"
  search:
    backgroundColor: "{colors.background-100}"
    textColor: "{colors.gray-900}"
    typography: "{typography.copy-13}"
    rounded: "{rounded.md}"
    padding: "0 12px"
    height: 36px
    borderColor: "{colors.gray-500}"
  header-row:
    backgroundColor: "{colors.background-200}"
    textColor: "{colors.gray-1000}"
    typography: "{typography.label-12}"
    rounded: "{rounded.lg}"
    padding: "0 12px"
    height: 32px
  picker:
    backgroundColor: "{colors.background-100}"
    textColor: "{colors.gray-1000}"
    typography: "{typography.copy-13}"
    rounded: "{rounded.lg}"
    height: 300px
    borderColor: "{colors.gray-500}"
  list-row:
    backgroundColor: "transparent"
    textColor: "{colors.gray-1000}"
    typography: "{typography.copy-13}"
    rounded: 0px
    padding: "8px 12px"
    height: 36px
    borderColor: "{colors.gray-alpha-400}"
  host-row:
    backgroundColor: "transparent"
    textColor: "{colors.gray-1000}"
    typography: "{typography.button-13}"
    rounded: "{rounded.md}"
    padding: 8px
    height: 40px
  notice:
    backgroundColor: "{colors.background-300}"
    textColor: "{colors.gray-900}"
    typography: "{typography.label-12}"
    rounded: "{rounded.md}"
    padding: "8px 12px"
---

<!-- COMPLETENESS_LEVEL: 1 — last audited 2026-12-19 -->

# Workbench Design System

## Overview

Workbench Design System is a restrained, dense design system for the Agents Hub Workbench: a native macOS developer tool where a developer picks a runtime, a provider and a model, inspects what the runtime supports, and sends one prompt. The aesthetic is Linear / Raycast / Xcode Inspector: system fonts, cool neutral surfaces, one blue accent, 13px body copy, and information carried by alignment and weight rather than frames.

This document is a summary of the approved prototype, not a second source. The chain is one-directional: the prototype HTML under `apps/workbench/design/` is the design, the tracked fixture beside it is its machine-readable extraction, and this file restates that fixture. On conflict the prototype wins; where the prototype is silent the decision and its reason are recorded here. Never edit the fixture or back-fill the prototype from this file.

All concrete token values live in the YAML frontmatter above (colors, typography, spacing, rounded, components). The sections below explain usage rules, design intent, and agent guidance. This is the Light theme; the Dark theme uses the same token names with different values and lives at `/DESIGN.dark.md`.

## Colors

Token values are defined in the frontmatter `colors:` map. Steps encode intent, not just lightness:

- `100` / `200` / `300` — default / hover / active background
- `400` / `500` / `600` — default / hover / active border
- `700` / `800` — solid fill / solid fill hover
- `900` / `1000` — secondary text and icons / primary text and icons

The prototype declares only the steps it uses; a missing step is a deliberate absence, not an invitation to interpolate one.

- **Surfaces.** `background-100` is the page, input and card surface; `background-200` is the header and both sidebars; `background-300` is the quiet notice strip. `background-100` is also the primary-button label color, so a primary button reads as blue fill with surface-colored text.
- **Borders and dividers.** Structural dividers between regions use `gray-400`; control borders use `gray-500`. Inside a list of model rows the divider is the translucent `gray-alpha-400`, so rows stay clean over any scroll position.
- **Text.** `gray-1000` for primary text; `gray-900` for labels, metadata, placeholders and disabled text. Selected host, list and model rows use `blue-900` text.
- **Accent.** `blue-700` is the single accent: primary button fill, focus outline, selected-model marker. `blue-800` is its hover. Selection tint is `blue-100` with `blue-900` text; `blue-400` is the search focus border. `blue-900` also colors the brand mark.
- **Status.** Green means ready, amber means warning, red means failure; each is a `100` tint background with a `900` foreground, used for dots, tags and text. Status color is always paired with a text label or an accessible name — never color alone.

The gray scale in this theme is cool and low-saturation; keep it that way when a new step is derived.

## Typography

Token values are defined in the frontmatter `typography:` map. Token naming is `{role}-{size}`.

- **Headings.** `heading-20` is the page title (Provider & Models); `heading-15` is a panel title (Discovery, Runtime Inspector, the brand). Headings carry negative letter spacing and weight 600.
- **Labels.** `label-12` is single-line scannable text: sidebar group titles, form labels, counts, notes, tags and table content. Labels are `gray-900`.
- **Copy.** `copy-13` is the body size and the default for everything else — list rows, inputs, the destination summary. Line height is tight because the tool is dense.
- **Buttons.** `button-13` is medium-weight control text; a selected or pressed control goes to weight 600 instead of changing size.
- **Mono.** `label-12-mono` is for model IDs, URLs, keyboard shortcuts and any machine string; it wraps anywhere so a long model ID never widens its column.

Numbers use tabular figures. Only weights 400, 500 and 600 appear; never add a fourth.

## Spacing & Layout

Token values are defined in the frontmatter `spacing:` and `rounded:` maps. Every spacing value is a whole multiple of `spacing.base`.

### Spacing scale

Three-step rhythm:

- `spacing.2` inside a group (icon + label, label + input, a tag's text and its padding)
- `spacing.3` between related groups (the search field and the picker, stacked form fields)
- `spacing.4` to `spacing.6` between sections (panel padding, between the settings bar and the catalog)

Panel padding is 24px vertical / 16–20px horizontal; the main column uses 24px top and 32px bottom. Composite values such as the 20px header padding are built from two steps, never declared as a new step.

### Layout

The shell is a header over three columns: Discovery sidebar (clamped 224–288px), main column (max 1040px content width, centered), Runtime Inspector (clamped 304–388px). The whole shell is capped at 1716px and centered. Above the desktop breakpoint each column scrolls on its own; below it the page scrolls as one.

The Provider & Models picker is a fixed-height two-column master-detail: providers on the left (30%, min 132px), model rows on the right at full column width. Both lists scroll independently and contain overscroll.

### Breakpoints

| Name | Range | Target |
|------|-------|--------|
| compact | ≤ 390px | Profile tabs in a two-column grid, tool buttons wrap |
| narrow | ≤ 700px | Single column: discovery stacks above the main column, hosts become a wrapping chip row, custom fields stack |
| medium | ≤ 840px | Profile tabs take a full header row, the offline notice is hidden |
| wide | ≤ 1050px | Two columns: discovery spans both rows, inspector moves under the main column |
| desktop | ≥ 1051px | Three columns with independent scrolling |

## Elevation & Depth

Hierarchy comes from tonal surfaces (`background-200` against `background-100`) and 1px `gray-400` dividers. Shadows are the exception: the prototype declares exactly one, `0 1px 2px {colors.gray-alpha-400}`, on the pressed segment button so the selected tab lifts off its track. No component in this system carries a card, popover or modal shadow; introduce one only with a prototype change that records it.

## Motion

The prototype declares no transition or animation: every state change is instant (0ms). Keep that default. If motion is later introduced it must be a short state change of about 150ms, honor `prefers-reduced-motion`, and never loop.

## Shapes

Border radius values are defined in the frontmatter `rounded:` map. One radius family per view: `md` for inputs, buttons and tags with a border; `lg` for the segmented control, the picker and the notice strip; `sm` for inline keyboard keys and small tags. List rows and sidebars are square because they are flush with their column. The status dot is a circle. Never mix rounded and sharp corners within one control.

## Components

Component tokens are defined in the frontmatter `components:` map. They reference other frontmatter keys via `{colors.*}`, `{typography.*}` and `{rounded.*}`.

### Button

**Variants.** `button-primary` is the single accent action (Send, Retry). `button-secondary` is the default bordered control. `button-flat` drops the border and is used inside the header tools and for the search clear button. `button-small` is a segment item inside `segment`.

**States (all variants).** Hover steps the background `background-100 → gray-200`; active steps to `gray-300`. Disabled uses `gray-100` fill with `gray-900` text and the default cursor. Focus-visible draws a 2px `blue-700` outline offset 2px outside the control; list rows use offset −2px so the ring stays inside the scroll container.

**Primary.** Fill `blue-700`, hover `blue-800`, transparent border.

**Selected (`aria-pressed`).** A selected segment item gets `background-100`, a `gray-alpha-400` inset border, weight 600 and the single elevation shadow. A selected host row or badge gets the `blue-100` / `blue-900` selection tint; a selected model row also carries that tint alongside a 3px inset `blue-700` marker on its leading edge and a check icon.

### Input

**Variants.** `input` is the text field and textarea (the prompt composer resizes vertically). `select` is the compact native menu used in the settings bar. `search` is the bordered field that wraps a leading icon, a borderless `input`, the shortcut key and the clear button.

**States.** Same hover and disabled progression as Button. Placeholder text is `gray-900`. Focus: the search wrapper shows a 2px `blue-400` outline and a `blue-700` border while the inner input shows no ring of its own. Error text renders in `red-900` with `role="alert"` directly under the fields; there is no error border style in the prototype.

### Tag and badge

`tag` is a small rounded label. Status tags swap to the matching tint (`green-100` / `amber-100` / `red-100` background with the `900` foreground) and carry a same-colored dot. A Profile badge (`tag profile`) uses the surface color with an inset `gray-400` ring so it reads as an outline, not a filled chip.

### Segmented control

`segment` is the track for the Profile tabs and the Light / Dark appearance toggle. Items are `button-small`; only the pressed item is lifted.

### Picker

`picker` is the master-detail frame: `rounded.lg`, `gray-500` border, fixed height so the two columns never resize when the filter changes. Each column starts with a `header-row` label on `background-200`. Provider rows and model rows are `list-row`; model rows separate with `gray-alpha-400`.

### Sidebar host row

`host-row` is a full-width transparent button: leading icon, runtime name, optional Profile badges, trailing status dot pushed to the end. Its icon is `gray-900` unless the row is selected.

### Keyboard key

`kbd` shows a shortcut inside the search field; it swaps with the clear button once a query exists.

### Notice

`notice` is the quiet strip (the offline-preview label): `background-300` fill, label typography, no border.

<!-- LEVEL3_PLACEHOLDER: Card, Modal, Tooltip and Menu/Dropdown component tokens — the Workbench prototype has none of these surfaces; add them when a view introduces one, deriving values from a prototype change. -->

## Voice & Content

The prototype ships an English and a Chinese string for every label; the rules below govern the English source.

- Sentence case for every label, button, heading and tab (`Execution mode`, `Retry`, `Provider & Models`). The system overrides the default Title Case because native macOS menus and inspector labels are sentence case.
- Actions are a verb or a verb plus noun: `Retry`, `Customize`, `Clear search`, `Switch to Chinese`.
- Status is a short adjective or past participle paired with a dot: `Ready`, `Not installed`, `Probe failed`.
- Errors state what happened and what to do next, as two sentences: `Startup handshake failed. Retry discovery to check support.`
- Empty states describe the next action: `Choose a verified runtime to see its catalog.`, `No matching providers or models.`
- Counts read `7 models` with a space-separated middle dot between counts (`2 providers · 7 models`); use numerals, never spell a number.
- No taglines, no explanatory subtitles, no "please", no marketing words. The brand suffix `Workbench` is a muted word beside the product name, not a slogan.

## Layout & Interaction Discipline

The default composition rules apply, with these recorded overrides:

- *Default: no extra dividers* → one 1px `gray-400` line separates each region (header / shell, sidebar / main, main / inspector, and between stacked inspector sections). Reason: the prototype is a bordered multi-pane tool; the line is what makes a pane a pane.
- *Default: no taglines or secondary labels* → a muted word after a heading is allowed only as the brand suffix, and a one-line note is allowed under a failed host row. Reason: both exist in the approved prototype and carry information, not decoration.
- *Default: reveal secondary actions on approach* → all actions stay visible; the only conditional control is the search clear button, which appears when a query exists and replaces the shortcut hint. Reason: the tool targets a desktop pointer and keyboard but must also work without hover.
- Icons: 16px glyph on a 24-unit viewBox, 1.65 stroke, current color, no fill; the brand mark is 24px; the check and task icons use a heavier stroke.
- Accent stays near 10% of the view: the primary button, focus rings, selected rows and the brand mark.
- Prefer the user's reduced-motion and forced-colors settings; keep the focus ring on every interactive element.

Acceptance is the rendered page: alignment, wrapping and overlap are judged on screen, not on the token values.

## Mapping to implementation

| DESIGN.md | Native Shell app |
|-----------|------------------|
| `colors.*` (Light and Dark) | `theme.cssVars.light` / `theme.cssVars.dark` in the app manifest, read through `token()`; appearance via `colorScheme()` |
| `typography.*`, `spacing.*`, `rounded.*`, `components.*` | A typed token module generated from this frontmatter pair; no raw hex literal in component code |
| Body breakpoints | Column-count decisions in the layout module |
| Body elevation, motion | Styles on the one component that uses them |

Consumers reference tokens by name. When this file changes, change the prototype first, regenerate the fixture, then bring this file and `DESIGN.dark.md` in line.

## Do's and Don'ts

- Use `gray-1000` for primary text, `gray-900` for labels and metadata.
- Keep `blue-700` for the primary action, focus and selection; never as decoration.
- Keep `background-*` for surfaces and `gray-*` for text and borders; they are separate scales and do not substitute.
- Pair every status color with a word or accessible name.
- Take font size, line height, color, spacing and radius from the frontmatter; never set them by hand.
- Don't add a color step, spacing step or font weight that the fixture does not declare.
- Don't mix rounded and sharp corners inside one control.
- Don't animate a state change.
