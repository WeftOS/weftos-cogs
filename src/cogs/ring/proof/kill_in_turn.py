#!/usr/bin/env python3
"""Kill-in-turn proof for the ring cog.

The chain, on one throwaway broker (WeftOS `crates/weftos-cogbus/examples/ring_chain.rs`):

    producer --TCP NDJSON--> ring-in (intake) --fleet.raw--> gateway (plain)
        --fleet.state--> ring-out (output) --fleet.durable--> collector (plain)

The producer sends {"id":"amr-<k>","n":i} lines and resends from its first unanswered or
`busy` line after any failure: an acknowledged line is the ring's responsibility. While it
runs, the gateway, the collector, ring-in and ring-out are each killed with SIGKILL and
restarted, in turn. Then:

- no loss: every acknowledged n reaches the collector's file;
- no replay past the cursor: every `publish-from` a ring logs (its first publish after an
  open or a rewind) is at cursor + 1;
- duplicates (at least once) are counted and reported, not failed.

usage: kill_in_turn.py --chain BIN --ring BIN --work DIR [--n 6000] [--rate 300]
Exit 0 when both checks pass. Writes DIR/report.json.
"""

import argparse
import json
import os
import signal
import socket
import subprocess
import sys
import threading
import time

SCHEMA = "senml.v1"


def token(name):
    return name.ljust(64, "-")


class Proc:
    """One chain member, restartable; each incarnation logs to its own file."""

    def __init__(self, name, argv, work, env=None):
        self.name, self.argv, self.work, self.env = name, argv, work, env or {}
        self.p, self.runs = None, 0

    def start(self):
        self.runs += 1
        log = open(os.path.join(self.work, f"{self.name}.{self.runs}.log"), "w")
        env = dict(os.environ, **self.env)
        self.p = subprocess.Popen(self.argv, stdout=log, stderr=subprocess.STDOUT, env=env)

    def kill(self):
        if self.p and self.p.poll() is None:
            self.p.send_signal(signal.SIGKILL)
            self.p.wait()

    def logs(self):
        for i in range(1, self.runs + 1):
            with open(os.path.join(self.work, f"{self.name}.{i}.log")) as f:
                yield i, f.read()


class Producer(threading.Thread):
    def __init__(self, addr, n, rate):
        super().__init__(daemon=True)
        self.addr, self.n, self.rate = addr, n, rate
        self.acked = set()
        self.busy = self.reconnects = 0
        self.done = False

    def run(self):
        nxt = 0
        while nxt < self.n:
            try:
                s = socket.create_connection(self.addr, timeout=5)
                f = s.makefile("rb")
            except OSError:
                self.reconnects += 1
                time.sleep(0.2)
                continue
            try:
                while nxt < self.n:
                    burst = list(range(nxt, min(nxt + 10, self.n)))
                    s.sendall(b"".join(
                        json.dumps({"id": f"amr-{i % 4}", "n": i}).encode() + b"\n" for i in burst))
                    refused = False
                    for i in burst:  # one answer per line, in order, even after a busy
                        line = f.readline()
                        if not line:
                            raise OSError("closed")
                        if line.startswith(b"ok") and not refused:
                            self.acked.add(i)
                            nxt = i + 1
                        elif line.startswith(b"busy"):
                            self.busy += 1
                            refused = True
                        else:
                            raise SystemExit(f"producer: unexpected answer {line!r} for {i}")
                    time.sleep(0.05 if refused else len(burst) / self.rate)
            except OSError:
                self.reconnects += 1
                time.sleep(0.2)
            finally:
                s.close()
        self.done = True


def collected(path):
    try:
        with open(path) as f:
            return [int(x) for x in f.read().split()]
    except FileNotFoundError:
        return []


def cursor_violations(proc):
    bad = []
    for run, text in proc.logs():
        for line in text.splitlines():
            if "publish-from" not in line:
                continue
            ev = json.loads(line.split(" ", 1)[1])
            if ev["pos"] != ev["cursor"] + 1:
                bad.append({"run": run, **ev})
    return bad


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--chain", required=True)
    ap.add_argument("--ring", required=True)
    ap.add_argument("--work", required=True)
    ap.add_argument("--n", type=int, default=6000)
    ap.add_argument("--rate", type=int, default=300)
    a = ap.parse_args()
    os.makedirs(a.work, exist_ok=True)
    sock = os.path.join(a.work, "bus.sock")
    out = os.path.join(a.work, "collected.txt")
    port = 17100

    broker = Proc("broker", [a.chain, "broker", sock], a.work)
    broker.start()
    for _ in range(100):
        if os.path.exists(sock):
            break
        time.sleep(0.1)
    else:
        sys.exit("broker never served its socket")

    common = ["--schema", SCHEMA, "--hold-ms", "2000", "--poll-ms", "100",
              "--interval", "2", "--bus", sock]
    gw = Proc("gateway", [a.chain, "gateway", sock], a.work)
    col = Proc("collector", [a.chain, "collector", sock, out], a.work)
    ring_in = Proc("ring-in", [a.ring, "--mode", "intake", "--listen", f"127.0.0.1:{port}",
                               "--out", "fleet.raw/ring-in", "--require", "fleet.state/gw",
                               "--dir", os.path.join(a.work, "ring-in"), "--name", "ring-in",
                               *common], a.work, {"WEFTOS_COGBUS_TOKEN": token("ring-in")})
    ring_out = Proc("ring-out", [a.ring, "--mode", "output", "--in", "fleet.state/gw",
                                 "--out", "fleet.durable/ring-out",
                                 "--dir", os.path.join(a.work, "ring-out"), "--name", "ring-out",
                                 *common], a.work, {"WEFTOS_COGBUS_TOKEN": token("ring-out")})
    chain = [col, ring_out, gw, ring_in]
    for p in chain:
        p.start()
    time.sleep(1.0)

    prod = Producer(("127.0.0.1", port), a.n, a.rate)
    prod.start()
    t0 = time.time()
    kills = []
    for at, p in [(4, gw), (10, col), (16, ring_in), (22, ring_out)]:
        while time.time() - t0 < at:
            time.sleep(0.05)
        p.kill()
        kills.append({"t": round(time.time() - t0, 2), "killed": p.name, "acked": len(prod.acked)})
        time.sleep(2.0)
        p.start()

    prod.join(timeout=300)
    deadline = time.time() + 60
    while time.time() < deadline and not prod.acked <= set(collected(out)):
        time.sleep(0.5)
    time.sleep(3)  # let replays settle so duplicates are counted fully

    got = collected(out)
    seen = set(got)
    missing = sorted(prod.acked - seen)
    viol = {p.name: cursor_violations(p) for p in (ring_in, ring_out)}
    for p in chain + [broker]:
        p.kill()
    report = {
        "n": a.n, "producer_done": prod.done, "acked": len(prod.acked),
        "collected_lines": len(got), "unique": len(seen),
        "duplicates": len(got) - len(seen), "missing": missing[:50],
        "missing_count": len(missing), "busy_answers": prod.busy,
        "producer_reconnects": prod.reconnects, "kills": kills,
        "publish_from_not_at_cursor_plus_1": viol,
        "runs": {p.name: p.runs for p in chain},
    }
    with open(os.path.join(a.work, "report.json"), "w") as f:
        json.dump(report, f, indent=2)
    print(json.dumps(report, indent=2))
    ok = prod.done and not missing and not any(viol.values())
    print("PROOF", "PASS" if ok else "FAIL")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
