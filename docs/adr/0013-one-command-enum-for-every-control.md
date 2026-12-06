---
status: accepted (built)
---

# Every menu item, button and key sends one `Cmd`

The editor has four ways to do the same thing: the menus, the toolbar buttons, the keyboard and the right-click menu. Each of them only pushes a `Cmd` (`src/editor.rs`) onto a list while the frame is drawn. After drawing, `WaveEditor::run` applies each command. The window never edits the sample inside a drawing closure.

This keeps the drawing code from borrowing the editor mutably while it also reads it, gives one place to see what an action does (undo label, marker shifts, selection afterwards), and means a shortcut can never drift from its menu item.

## Considered Options

- **Closures on each button:** shorter per button, but the same action ends up written two or three times, and egui's borrowing makes each one awkward.
- **A trait per command:** more structure than a 40-command editor needs.

## Consequences

- A new action is a `Cmd` variant, an arm in `run`, and whichever menu items, buttons or keys trigger it.
- Edits go through `WaveEditor::edit`, which takes the project lock once, pushes undo, applies the edit to the selection (or the whole sample) and bumps the version so the caches redraw ([ADR 0004](0004-the-audio-thread-only-try-locks.md)).
- Commands run after the frame, so a command can't see a half-drawn window; the cost is that its effect shows on the next frame.
