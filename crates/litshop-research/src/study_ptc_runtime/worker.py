"""Trusted fixed entry inside an accepted isolated stage only; never a sandbox."""
import json
import os
import runpy
import sys

def _take():
    line = sys.stdin.buffer.readline(32770)
    if not line.endswith(b"\n") or len(line) > 32769:
        raise ValueError("invalid frame")
    return json.loads(line)

def _send(value):
    data = json.dumps(value, ensure_ascii=False, allow_nan=False,
                      separators=(",", ":")).encode()
    if len(data) > 32768:
        raise ValueError("oversize")
    sys.stdout.buffer.write(data + b"\n")
    sys.stdout.buffer.flush()

class _Context:
    seq = 1
    def call(self, name, args):
        seq = self.seq
        self.seq += 1
        _send({"op": "call", "seq": seq, "name": name, "args": args})
        reply = _take()
        if reply.get("op") != "result" or reply.get("seq") != seq:
            raise ValueError("invalid result")
        return reply["data"]

def _main():
    context = _Context()
    try:
        opening = _take()
        if opening.get("op") != "run" or opening.get("v") != 1:
            raise ValueError("bad hello")
        entry = os.path.join(os.path.dirname(os.path.abspath(__file__)), "artifact.py")
        function = runpy.run_path(entry)["run"]
        value = function(opening["input"], context)
        _send({"op": "done", "seq": context.seq, "data": value})
    except BaseException:
        _send({"op": "fail", "seq": context.seq})
        raise SystemExit(1)

if __name__ == "__main__":
    _main()
