---
status: accepted (built)
---

# Recording goes through a lock-free ring, with three ways to start

The audio thread can't append to a `Vec` without allocating, so it writes recorded frames into a fixed ring of stereo frames (30 seconds). The editor drains the ring into the sample every frame. Stopping drains what's left.

Like Edison, a recording can start three ways, set by the *Start* menu:

- **Now:** as soon as REC is armed.
- **On input:** when the input crosses the *Threshold*, which you drag on the meter. The 0.25 s before it is kept, so the attack isn't cut off.
- **On play:** only while the host plays.

*Append* adds the recording to the end of the sample instead of replacing it. *Monitor* switches the live input through to the output on or off while you record. *Follow* makes the host's transport play and stop the sample, from the selection start or the top.

## Consequences

- If the editor window is closed while recording, nothing drains the ring, and after 30 seconds new frames are dropped (counted in `Ring::dropped`). Keep the window open while recording.
- The recording is the plugin's input: put the plugin where the audio you want is on the mixer track.
- Looping a host region over several takes isn't built in; use *On play* and *Append*.
