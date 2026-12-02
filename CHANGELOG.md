# Changelog

Product tags of this repository. Crate versions are not required to match the tag.
The import marker remains `weftos-0.8.3-import.1`. Wire protocol remains `weftos.cog.v1`.

## Unreleased

- T8L radio manager, built as single-purpose cogs (plan: `docs/plans/t8l-radio-cogs.md`, guide: `docs/guides/t8l-radio-manager.md`):
  - `t8l-link` (ADR-193) reads and writes RadioMaster T8L settings over USB serial and can stream its live channels as gamepad frames (`--channels`). The protocol is reverse-engineered from the vendor's web configurator (`docs/hardware/t8l-protocol.md`). Writes wait until the radio identifies itself. Bind is refused until the ELRS parameter list format is decoded.
  - `gamepad-in` (ADR-190) reads any HID joystick or gamepad.
  - `gamepad-map` (ADR-191) applies deadzone, curve, calibration and per-game TOML profiles.
  - `virtual-pad-out` (ADR-192) presents the mapped input as a virtual Xbox 360 pad on Windows. Its driver, ViGEmBus, is retired upstream.
  - `cog-t8l-scope` is the egui companion app (native and WASM).
- Each of these cogs is a library plus a thin binary. The library builds for `wasm32-unknown-unknown`, so the cogs can run on Android, iOS and in a browser with host-supplied I/O.
- None of this has been tested on hardware yet.

## v0.1.1

- Sensor Explorer serves `GET /mcp`, a guide for people and agents: how to connect, the key scopes, the tool list, and how a proposal stays pending until a person approves it.
- New cog `bme280` for the catalog module `bme280` (Bosch BME280, I2C 0x76/0x77). Compensation follows Bosch driver v3.5.1 integer formulas. The catalog file is unchanged. Artifacts from the cross-build are unsigned.

## v0.1.0

Sensor Explorer MCP:

- `request_new_item` returns the Project, Module, and Chip schema (including BuyLink, DocLink, and Firmware) when asked, and stores a filled record as a pending contribution.
- A deterministic intake filter screens MCP tool arguments before they are stored or queried. It refuses prompt injection, sexual content, video links, spam, and oversized input, and the refusal does not repeat the submitted text.
- `add_part` and `promote_from_pool` stay pending and pass through the same filter.

Signed release artifacts are not part of this tag. The cog signing key is not in this repository.
