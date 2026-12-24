# How a consumer uses the durable ring

This chapter is for the code that sits on top of `cog-ring-core`: a bot host, a gateway, a
collector. It assumes you have read the first part of
[the durable ring guide](durable-ring.md) (the files, the crash model and the two full-ring
policies). The record, intake and requeue code below is taken from `crates/cog-ring-core/tests/consumer.rs`, where the whole example is compiled and run. The handling loop is a sketch of what that test does.

The running example is a bot host. Clients send it commands over a socket. Each command
should be taken in quickly, survive a host restart, and be acted on once even though the
ring can deliver it twice.

## What the host needs, and what the ring gives

| The host needs | The ring gives |
|---|---|
| Take a message and tell the sender it is safe | `append` or `append_keyed`, then `commit`. Acknowledge only after `commit` returns |
| Recognise a repeat from the sender | `append_keyed(topic, seq, body)`, answering `Keyed::Duplicate` |
| Get the exact bytes back, after a restart too | Every record is SHA-256 checked. `Entry::body` is the bytes you appended |
| Process in order, in batches | `unpublished(max)` or `committed_after(after, max)`, then one `advance` per batch |
| Resume after a restart without redoing finished work | The cursor is durable. `open` returns everything past it |
| Refuse when full, with an answer the sender can retry | `RingError::Full` under `WhenFull::Backpressure`. Nothing is dropped |
| Put an item back at the end | Append, commit, advance. Head only. A crash can repeat, never lose |
| One ring per principal and bot | One directory each. The ring has no notion of either |

## One ring per stream, not one ring with many topics

The cursor belongs to the ring, not to a topic. `advance(pos)` marks everything at or below
`pos` as done on every topic. So topics are good for keys (each has its own seq and its own
duplicate check) and bad for independent pacing.

A bot host that has host input, deferred awaits and drafts should open three rings per bot,
not one ring with three topics:

```text
<root>/<principal>/<bot>/host-input/    Backpressure
<root>/<principal>/<bot>/awaits/        Backpressure
<root>/<principal>/<bot>/drafts/        DropOldest
```

With one ring, a record that cannot be handled holds every record behind it, and the three
streams could not have different full-ring policies. The ids in the path must be escaped
before joining; see the layout rules in the main guide.

## The record

The ring stores bytes. The host decides what they mean. For the host-input ring each
record carries the acceptance nonce first, then the payload:

```rust
struct SendRecord {
    nonce: [u8; 16],
    payload: Vec<u8>,
}

impl SendRecord {
    fn encode(&self) -> Vec<u8> {
        let mut b = self.nonce.to_vec();
        b.extend_from_slice(&self.payload);
        b
    }

    fn decode(body: &[u8]) -> Option<Self> {
        let (nonce, payload) = body.split_first_chunk::<16>()?;
        Some(Self { nonce: *nonce, payload: payload.to_vec() })
    }
}
```

A real record would also carry a digest of the body and a version byte. The point is that
the nonce is inside the stored bytes, so a replay after a restart presents the same nonce
that the sender first used, and the host's ledger can answer with the first result.

## Taking input

```rust
fn send(ring: &mut OrderedRing<impl Storage>, n: u8) -> Result<Keyed, RingError> {
    let rec = SendRecord { nonce: [n; 16], payload: vec![n; 10] };
    // The sender numbers its messages, so a redelivery has the same seq and is refused.
    ring.append_keyed("send/bot-1", u64::from(n), &rec.encode())
}
```

The connection handler appends, and the host commits once for the whole batch of input
that arrived together, then answers each sender:

1. Call `send` for each message. `Stored` means a new record. `Duplicate { last }` means
   the sender is repeating itself; answer it as if it had been stored, with the result of
   the first one if you have it.
2. Call `commit()` once. If it returns an error, answer nothing and treat the batch as not
   stored.
3. Acknowledge each sender.

If the ring is full, `append_keyed` returns `Err(RingError::Full)` and nothing is stored.
Answer the sender with a retryable error. Do not record anything against the sender's
nonce in your own ledger: the message was never accepted, so a retry with the same nonce
must be treated as new. If you retain a rejection per nonce, a ring-full refusal must not
go through that path.

`TooLarge` is permanent for that message: answer with a non-retryable error. `Poisoned`
and `Io` mean the ring needs attention; stop taking input, close the ring and reopen it.

## Handling, and the replay after a restart

The host loop takes a batch past the cursor, handles it, and releases it:

```rust
let batch = ring.unpublished(64)?;
for entry in &batch {
    let rec = SendRecord::decode(&entry.body).ok_or(BadRecord)?;
    ledger.handle(&rec);          // acts once per nonce; a repeat returns the first result
}
if let Some(last) = batch.last() {
    ring.advance(last.pos)?;      // release only after the ledger has recorded the result
}
```

The order matters. The cursor must advance only after the ledger has durably recorded
the outcome of each record. If the host crashes between the two, the record comes back, the
nonce is already in the ledger, and the ledger returns the first result without acting
again. That is the tested path:

1. Three messages are appended, one is a duplicate redelivery, all are committed.
2. The host handles message 1 and advances. It handles message 2 and "crashes" before
   advancing.
3. The ring is reopened. `cursor()` is 1, and `unpublished` returns messages 2 and 3 with
   the nonce bytes they were stored with.
4. The ledger handles both. Message 2 is a repeat, so it is not acted on a second time.
5. The sender's seq counter survived the restart: message 3 sent again is `Duplicate`.

If handling a batch is slow, advance in smaller batches so a crash repeats less work. If
`unpublished` is cheap to repeat, advance once per batch to save fsyncs. One `advance`
costs a cursor fsync plus a slot fsync for each slot it retires.

## Putting a record back at the end

Some records cannot be finished yet: an await that is not ready, a send that must wait for
a retry window. Leaving them at the head blocks everything behind them, because the cursor
cannot pass them. Move them to the tail instead:

```rust
fn requeue_head(ring: &mut OrderedRing<impl Storage>, head: &Entry) -> Result<(), RingError> {
    assert_eq!(head.pos, ring.cursor() + 1, "only the head can be requeued");
    ring.append(&head.topic, &head.body)?; // 1. the copy goes to the tail
    ring.commit()?;                        // 2. and is durable
    ring.advance(head.pos)                 // 3. only now release the original
}
```

The three steps are in this order for a reason.

- Advance before the copy is committed, and a crash loses the record.
- A crash after the commit and before the advance leaves the original and the copy. The
  record repeats. Because the copy carries the same nonce, the ledger acts once. This is
  the second test in `tests/consumer.rs`.
- A crash before the commit leaves the original only, as if nothing had happened.

The copy is a new record: it gets a new position, and `append` gives it the topic's next
seq. If the record's identity matters, keep it in the body (the nonce, an await id), not in
the position or seq.

If the copy cannot be appended because the ring is full, the original stays where it is
and the head stays stuck. That is the same as before the requeue, and the ring is full
for the same reason: nothing is advancing. Handle it as a full ring.

### The limit

`advance(pos)` releases everything at or below `pos`. So the requeue only works on the
first unpublished record. If you requeue record 5 while records 3 and 4 are unhandled, the
`advance(5)` marks 3 and 4 as done without handling them. The `assert_eq!` above stops
that. To put back a record that is not the head, handle the ones in front of it first, or
keep it in a ring of its own.

The ring has no single-step requeue and none is promised. One would need a change to the
on-disk format, which needs a design and the owner's go.

## When the ring is full

Under `Backpressure`, `append` returns `Full` once every slot holds unpublished records.
The test fills a ring until the refusal, checks that `backlog()` equals the number stored
(so the refusal lost nothing), advances, and appends the same record again, successfully.

Drafts are different. A draft is replaceable and the newest is the one that counts, so a
drafts ring uses `DropOldest`. Appends never fail for lack of room, and a loss is counted:

```rust
let a = ring.append("draft/bot-1", &body)?;
dropped += a.dropped;
```

Report `Stats::dropped` somewhere visible. A loss unit is one slot. Do not use `DropOldest`
for sends.

## Isolation

Each bot and kind has its own directory, so there is nothing to leak between them. The
last test opens two bots' host-input rings under one principal and shows that a record
appended to one is not seen by the other, that positions are per ring, and that a second
writer on the same directory is refused.

Build the path from escaped ids, never from raw strings. Set the permissions on the
principal directory to the service user that owns it. A host that runs many bots in one
process holds a lock and `slots + 3` file descriptors per ring.

## What a consumer must handle

- **Repeats.** Anything after the cursor can come back. Key your work on something in the
  record.
- **Gaps.** Positions are not promised to be consecutive. After a crash that loses
  uncommitted records the next position is reused, and after `DropOldest` positions skip.
  Do not use a position as an id. Use the nonce or an id of your own.
- **A bad record.** `unpublished` returns `Gone(pos)` if a record cannot be read back.
  Decide whether to skip it (advance past it) or stop; the ring will not decide for you.
- **A poisoned ring.** Close and reopen. Do not keep appending to a ring that returned
  `Poisoned`.
- **Platform.** `FileStorage` is Unix only. On Windows, or in a browser, implement
  `Storage` over the platform's files. The rules a backend must keep are in the trait's
  documentation.

## What it does not do

- It does not give one cursor per topic or per reader.
- It does not requeue a record behind the head, or in one step.
- It does not index or search. Records are read in order only.
- It does not protect against a disk that lies about fsync, and its kill tests do not prove
  power-loss behaviour.
- It does not know about principals, bots, quotas or permissions.
