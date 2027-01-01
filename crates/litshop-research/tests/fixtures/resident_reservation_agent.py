"""Controlled synthetic ACP peer for exact reservation admission, not a model."""
import json
import sys
import time
import xml.etree.ElementTree as ET
from xml.sax.saxutils import escape

mode = sys.argv[1]
session = "fixture-reservation-" + mode
ext = "litshop.researchTools"
serial = 100
work = None
pending = None

def emit(body):
    print(json.dumps({"jsonrpc": "2.0", **body}, ensure_ascii=False), flush=True)

def native(turn, name, args, ok=True):
    global serial
    serial += 1
    emit({"id": serial, "method": "_litshop/research/call", "params": {
        "sessionId": session, "turnId": turn, "callId": "reservation-" + str(serial),
        "name": name, "arguments": args}})
    response = json.loads(sys.stdin.readline())
    assert response["id"] == serial
    if not ok:
        assert "error" in response, response
        return None
    assert "result" in response, response
    return response["result"]["value"]

def delegates():
    # Both transports use the exact same typed arguments. Native also
    # challenges invalid inputs to the same dispatcher.
    yield "load", {"name": "read_coordinator_progress"}, True
    yield "load", {"name": "delegate_study_task"}, True
    current = yield "read_coordinator_progress", {}, True
    old_verifier = next(row["candidate_id"] for row in current["candidates"] if row["role"] == "verifier")
    def args(role, name, deps=(), intent=None, revision=None):
        # Every read returns a fresh bounded capability pool; never reuse
        # those aliases after another read, even when the roles are unchanged.
        candidate = next(row["candidate_id"] for row in current["candidates"] if row["role"] == role)
        out = {
            "expected_schedule_revision": current["schedule_revision"] if revision is None else revision,
            "title": name, "prompt": "Controlled local reservation fixture", "dependencies": list(deps),
            "candidate_id": candidate}
        if intent is not None:
            out["intent"] = intent
        return out
    ordinary = yield "delegate_study_task", args("executor", "Ordinary exec"), True
    assert ordinary["status"] == "pending" and ordinary["dispatched"] is False
    assert ordinary.get("intent", "one_shot") == "one_shot"
    current = yield "read_coordinator_progress", {}, True
    if mode == "native":
        prior = args("verifier", "Stale candidate", intent="resident_verifier")
        assert prior["candidate_id"] != old_verifier
        prior["candidate_id"] = old_verifier
        yield "delegate_study_task", prior, False
        yield "delegate_study_task", args("executor", "Invalid role", intent="resident_verifier"), False
        yield "delegate_study_task", args("verifier", "Bad dependency", (ordinary["task_id"],), "resident_verifier"), False
        yield "delegate_study_task", args("verifier", "Invalid intent", intent="unknown"), False
    reserved = yield "delegate_study_task", args("verifier", "Dedicated verify", intent="resident_verifier"), True
    assert reserved["status"] == "pending" and reserved["dispatched"] is False and reserved["intent"] == "resident_verifier"
    old_revision = current["schedule_revision"]
    current = yield "read_coordinator_progress", {}, True
    if mode == "native":
        yield "delegate_study_task", args("verifier", "Duplicate", intent="resident_verifier"), False
        yield "delegate_study_task", args("verifier", "Stale delegation", revision=old_revision), False
    verifier = yield "delegate_study_task", args("verifier", "Ordinary verify"), True
    assert verifier["status"] == "pending" and verifier["dispatched"] is False
    assert verifier.get("intent", "one_shot") == "one_shot"
    assert len({ordinary["task_id"], reserved["task_id"], verifier["task_id"]}) == 3

def next_xml(value=None):
    global pending, serial
    try:
        if pending is None:
            pending = next(work)
        else:
            pending = work.send(value)
    except StopIteration:
        pending = None
        return "Reservation topology recorded."
    name, args, expected = pending
    assert expected
    serial += 1
    return '<tool_call name="' + name + '" id="reservation-' + str(serial) + '"><arguments>' + escape(json.dumps(args, separators=(",", ":"))) + '</arguments></tool_call>'

def child_prompt(turn, text):
    # The same Verifier profile may become an ordinary one-shot or the
    # separately reviewed resident. No outside source is authorized here.
    if "Bibliographic verification work items" in text:
        assert mode == "verifier" and "official_source" in text
        return "No official source was approved."
    for name in ("task_descriptor", "phase_report", "complete"):
        native(turn, "load", {"name": name})
    native(turn, "task_descriptor", {"title": "Local task", "summary": "Synthetic controlled ordinary worker"})
    native(turn, "phase_report", {"phase": "local check", "report": "ACTUAL-ORDINARY-" + mode})
    time.sleep(0.2)
    report = "ACTUAL-ORDINARY-" + mode
    receipt = native(turn, "complete", {"outcome": "completed", "report": report,
        "checklist": [], "dependencies": []})
    assert receipt["report_recorded"] is True
    return report

for line in sys.stdin:
    event = json.loads(line)
    method, params, request = event["method"], event.get("params", {}), event.get("id")
    if method == "initialize":
        capabilities = {"sessionCapabilities": {"systemPrompt": {}}}
        if mode != "xml":
            capabilities["_meta"] = {ext: {"version": 1}}
        result = {"protocolVersion": 1, "agentCapabilities": capabilities, "authMethods": []}
    elif method == "session/new":
        assert not params.get("mcpServers")
        result = {"sessionId": session}
    elif method == "session/prompt":
        prompt = params["prompt"][-1]["text"]
        if mode == "xml":
            if prompt.startswith("<tool_result "):
                frame = ET.fromstring(prompt)
                assert pending is not None and frame.attrib["name"] == pending[0]
                answer = next_xml(json.loads(frame.find("untrusted_json").text))
            else:
                assert prompt == "Reserve resident and organize ordinary tasks"
                work = delegates()
                pending = None
                answer = next_xml()
        elif mode == "native":
            assert prompt == "Reserve resident and organize ordinary tasks"
            turn = params["_meta"][ext]["turnId"]
            sequence = delegates()
            try:
                operation = next(sequence)
                while True:
                    operation = sequence.send(native(turn, *operation))
            except StopIteration:
                pass
            answer = "Reservation topology recorded."
        else:
            turn = params.get("_meta", {}).get(ext, {}).get("turnId")
            answer = child_prompt(turn, prompt)
        emit({"method": "session/update", "params": {"sessionId": session, "update": {
            "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": answer}}}})
        result = {"stopReason": "end_turn"}
    elif method == "session/cancel":
        continue
    elif method == "session/close":
        result = {}
    else:
        raise AssertionError(method)
    if request is not None:
        emit({"id": request, "result": result})
