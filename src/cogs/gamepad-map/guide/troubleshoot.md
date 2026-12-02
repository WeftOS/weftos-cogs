# Troubleshooting

> What the counters mean when output stops.

Read the summary line on stderr.

| Counter | Meaning | What to do |
|---|---|---|
| `malformed` | The line was not JSON, was not a frame or profile message, or had a bad body | Check what the upstream cog writes. The first few reasons are printed |
| `unmappable` | The active profile reads an axis, button or hat the frame does not have, a code the frame does not list, or the numbers gave no finite result | The profile expects more inputs than the controller sends. Pick another profile or fix the code or index. The frame is refused, never padded with zeros |
| `foreign` | A well-formed message of another schema (for example the radio cog's `t8l.state.v1`) shared the pipe | Nothing: it is skipped on purpose and not an error |
| `no_reading` | The frame's `health` was not `ok`: no controller, no input layer, or an ambiguous `--device` | Look at `gamepad-in`; nothing here is wrong |
| `oversized` | A line over 64 KiB | The upstream cog is not writing one frame per line |
| `profile_errors` | A profile message was refused: bad name, missing file, unknown key or a value out of range | The reason is printed. The previous profile stays active |

If nothing comes out at all and stdin is a pipe, check that the cog before it is running. With no `--bus`, the cog exits when its input ends.

On Windows the cogbus does not exist. Use the pipe form.
