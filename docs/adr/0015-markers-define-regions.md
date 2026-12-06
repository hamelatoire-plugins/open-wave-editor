---
status: accepted (built)
---

# Markers are the only thing that defines regions

Edison has both markers and regions with their own properties (purpose, trigger note, names). Here a region is simply the stretch between one marker and the next, with the start of the sample and its end as the outer edges. A marker has a position and a number; markers are kept sorted and renumbered whenever one is added or removed.

Double-clicking selects the region under the pointer, *Select region at the play head* does the same from the keyboard, *Auto slice* places markers at detected hits (snapped to a zero crossing), and *Export regions* writes each region as `region_NN.wav` (24-bit) into a folder.

## Considered Options

- **Separate region objects:** more to edit and keep consistent. Slicing a loop only needs cut points.
- **Per-marker properties (trigger notes, purposes):** these belong to a sampler. Open Pad Sampler already chops samples into pads.

## Consequences

- Every edit that changes the length moves the markers with it: Delete removes the markers inside and shifts the later ones, Trim keeps and shifts the ones inside, Paste insert and Insert silence push the later ones, Change speed rescales them (`remove_range_from_markers` and the arms in `WaveEditor::run`).
- Markers are saved with the session ([ADR 0006](0006-the-session-carries-the-audio.md)).
- There is no marker dragging or renaming yet; delete the nearest marker from the right-click menu and add it again.
