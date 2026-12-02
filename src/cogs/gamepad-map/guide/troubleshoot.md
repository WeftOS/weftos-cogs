# Troubleshooting

> What the counters mean when output stops.

Read the summary line on stderr.

| Counter | Meaning | What to do |
|---|---|---|
| `malformed` | The line was not JSON, was not a frame or profile message, or had a bad body | Check what the upstream cog writes. The first few reasons are printed |
| `unmappable` | The active profile reads an axis, button or hat the frame does not have | The profile expects more inputs than the controller sends. Pick another profile or fix the index. The frame is refused, never padded with zeros |
| `oversized` | A line over 64 KiB | The upstream cog is not writing one frame per line |
| `profile_errors` | A profile message was refused: bad name, missing file, unknown key or a value out of range | The reason is printed. The previous profile stays active |

If nothing comes out at all and stdin is a pipe, check that the cog before it is running. With no `--bus`, the cog exits when its input ends.

On Windows the cogbus does not exist. Use the pipe form.
