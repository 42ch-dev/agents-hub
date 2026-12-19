---
version: 0.1.0
name: "Workbench Design System"
description: "Workbench Design System is a restrained, dense design system for the Agents Hub Workbench, a macOS native developer tool. This is the Dark theme. The Light theme uses the same token names with different values and lives at /DESIGN.md."

colors:
  # ── Background surfaces (dark) ──
  background-100: "#1c1f24"
  background-200: "#181b20"
  background-300: "#23272e"

  # ── Gray (solid — text and opaque fills on dark) ──
  gray-100: "#292e36"
  gray-200: "#303640"
  gray-300: "#3b424d"
  gray-400: "#343a43"
  gray-500: "#454e5b"
  gray-600: "#667282"
  gray-700: "#8995a4"
  gray-800: "#a6afbc"
  gray-900: "#b1bbc9"
  gray-1000: "#eef1f5"

  # ── Gray alpha (translucent borders and shadows) ──
  gray-alpha-400: "#e5edff21"
  # LEVEL2_PLACEHOLDER: gray-alpha-100..600 — mirror DESIGN.md once the prototype declares them.

  # ── Accent — Blue (primary action, selection, focus on dark) ──
  blue-100: "#253b59"
  blue-400: "#5682bc"
  blue-700: "#98c3ff"
  blue-800: "#b9d6ff"
  blue-900: "#b5d4ff"
  blue-1000: "#102642"

  # ── Accent — Green (ready on dark) ──
  green-100: "#19382d"
  green-900: "#8fdfb5"

  # ── Accent — Amber (warning on dark) ──
  amber-100: "#43321c"
  amber-900: "#ffd185"

  # ── Accent — Red (error, probe failed on dark) ──
  red-100: "#452829"
  red-900: "#ffaaa8"

  # LEVEL2_PLACEHOLDER: red-700 and amber-700 solid fills, and teal / purple / pink scales — mirror DESIGN.md; never add here first.
  # LEVEL3_PLACEHOLDER: wide-gamut P3 equivalents (`*-p3`) in oklch() — mirror DESIGN.md.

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
  # LEVEL2_PLACEHOLDER: a third heading level — mirror DESIGN.md.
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
  # LEVEL2_PLACEHOLDER: 32px / 40px / 64px / 96px steps — mirror DESIGN.md.

rounded:
  sm: 4px
  md: 6px
  lg: 8px
  # LEVEL2_PLACEHOLDER: full — mirror DESIGN.md.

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

<!-- COMPLETENESS_LEVEL: 1 — dark theme companion to DESIGN.md -->

# Workbench Design System — Dark

## Overview

Workbench Design System Dark is the dark theme companion to Workbench Design System. Token names are identical to `/DESIGN.md`; only the color values change. Every token in the frontmatter above has a corresponding entry in DESIGN.md.

Switch to dark by loading these values in place of the Light ones. Consumers reference tokens by name, so the switch is transparent. When DESIGN.md changes, update this file with the dark-equivalent values from the same fixture.

## Colors

Token values are defined in the frontmatter `colors:` map.

- **Surfaces invert with a twist.** `background-200` (header and sidebars) is darker than `background-100` (page and inputs) in dark, where it was lighter in Light: the panes recede and the working surface comes forward. `background-300` stays the quiet notice strip.
- **Gray scale is inverted.** `gray-1000` is primary text, `gray-900` labels and metadata, `gray-100` disabled fill. `gray-400` remains the structural divider and `gray-500` the control border; note that in dark `gray-400` is darker than `gray-300`, as the prototype declares.
- **Alpha.** `gray-alpha-400` is a light-based translucent color in dark, where it was dark-based in Light.
- **Accent flips roles.** `blue-700` becomes a light blue: it is still the focus outline and selection marker, but the primary button now reads as light blue fill (`blue-800` on hover) with a deep `blue-1000` label. `blue-100` / `blue-900` remain the selection tint and its text.
- **Status.** The `100` tints go deep and the `900` foregrounds go light, so green, amber and red text keep contrast on dark surfaces.

## Typography, Spacing and Shapes

Typography, spacing and rounded tokens are identical to DESIGN.md; copy them verbatim. Breakpoints, layout and the spacing rhythm also inherit from DESIGN.md and are not restated here.

## Elevation & Depth, Motion

Same rules as DESIGN.md. The one declared shadow keeps its token reference and therefore uses the dark `gray-alpha-400` value automatically.

## Components

Component tokens are defined in the frontmatter `components:` map with the same names and structure as DESIGN.md; every color reference resolves against the dark `colors` map above. States, sizes and focus follow DESIGN.md. One dark-specific reading: a pressed segment item lifts with a `background-100` fill that is lighter than its track, exactly as in Light.

<!-- LEVEL3_PLACEHOLDER: Card, Modal, Tooltip and Menu/Dropdown component tokens — mirror DESIGN.md. -->

## Voice & Content, Layout & Interaction Discipline

Identical to DESIGN.md; copy rules and composition are theme-independent.
