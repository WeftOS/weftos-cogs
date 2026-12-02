# Start here

> Read a RadioMaster T8L's settings over USB, and change them only when asked.

`t8l-link` is the one cog that talks to the radio. It opens the T8L's USB serial port, reads the device info and the stick and trim settings, and publishes them. Other tools (the T8L companion app, a game-controller mapper) read what it publishes and send it commands.

## The short path

1. **Plug in the radio** in its USB serial mode and find its port. → see **Set up**
2. **Try it without the radio.** `cog-t8l-link --once --simulate` prints what a connected radio would produce, marked simulated. → see **Set up**
3. **Read the radio.** `cog-t8l-link --once --device <port>` reads the version and settings and writes nothing. → see **Set up**
4. **Send commands** only when you mean to change something. → see **What can change the radio**

## How the signal flows

```diagram
flow
```

## Honest limits

- The protocol was worked out from the vendor's public web page, not from captures or firmware, and has not been tried on a real radio. The first run on hardware is the test. The **API** page lists what is not established.
- Nothing is written at start. Reads and a once-a-second status poll are the only traffic until a command arrives (with `--channels`, a 50 Hz channel read too, also a read). Writes are refused until the radio has identified itself as a T8L.
- Firmware flashing is not implemented.
