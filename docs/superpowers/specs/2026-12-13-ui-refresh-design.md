# Overworld UI refresh — design

Approved by the owner on 2026-12-13 after the first real-game tests. The owner liked the
game theming and found the rest of the interface basic.

## Intent

Make the app look and feel like a modern desktop product, with the running game's identity
carried through the whole window. Visual and layout change only: every behaviour, command,
event and setting stays as it is.

## Approaches considered

1. Restyle in place (new colours, radii, shadows on the current layout). Cheapest, but the
   layout itself (banner, text list, long settings form, pop-up player) is what reads as basic.
2. **New layout and visual language on the existing components and data flow (chosen).**
   Changes what the owner sees everywhere while keeping the tested logic.
3. Adopt a component library. Rejected: adds weight and a generic look, and fights the
   per-game theming.

## Design

- **Theme carries the window.** A blurred, darkened wash of the game's hero artwork sits
  behind the whole app; panels are translucent "glass" surfaces above it. With no game the
  default theme uses a quiet gradient. Theme changes cross-fade. Text contrast must hold on
  any artwork (WCAG AA for body text) — a scrim guarantees it.
- **Hero header.** Game logo or title large at the left; a live status pill (pulsing dot,
  state, encoder, buffer length); a primary "Save clip" button showing the hotkey; a quiet
  "Don't record this" action.
- **Icon sidebar.** Game covers/icons with clip counts and an active indicator, "All clips"
  at the top; Library, Settings and About as icon buttons at the bottom; tooltips and
  accessible names throughout.
- **Clip cards.** Thumbnail-first 16:9 cards; duration badge and game icon overlaid; hover
  (or focus) preview that scrubs through the clip with the pointer; title and tag chips
  beneath; actions revealed on hover/focus plus the existing context menu.
- **Player view.** A full view, not a small pop-up: video large at the left; at the right a
  track mixer (one labelled switch per audio track, the mix updating as today), then name,
  tags and actions.
- **Settings.** Sections with a side navigation — Recording, Audio, Games, Hotkey, Storage,
  About — as cards with switches, sliders and segmented controls instead of one long form.
- **Motion.** Restrained: card lift, view transitions, an in-app toast when a clip saves or
  fails. All motion respects `prefers-reduced-motion`.
- **Custom title bar.** The window draws its own title bar in the app's style, with working
  drag, minimise, maximise/restore and close (close keeps today's behaviour), double-click
  to maximise, and Windows snap behaviour preserved as far as the platform allows.

## Non-goals

No new features beyond those listed; no change to recording, audio, detection or storage;
no light theme; no component library.

## Anti-goals

Illegible text over bright artwork; motion that costs frames while a game runs (the window
is usually hidden or in the background — animations must not run when it is hidden); a
title bar that breaks dragging, snapping or closing.

## Left to the builder

Exact spacing, type scale, icon set (inline SVG, no icon font download), and how the
preview scrub is implemented, within the constraints above.
