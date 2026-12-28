#!/usr/bin/env python3
"""Minimal litshop-native ACP v1 agent-side reference; standard library only.

This is an integration example for an explicitly trusted local agent executable.
It is not a sandbox or provider adapter. Default model is a deterministic stub.
The host, not this process, owns authorization and write confirmation.
"""
from __future__ import annotations

import copy
import json
import math
import os
import queue
import re
import sys
import threading
import time
import uuid
from dataclasses import dataclass
from typing import Any, BinaryIO, Protocol

EXTENSION = "litshop.researchTools"
LIST = "_litshop/research/list"
CALL = "_litshop/research/call"
NAME = re.compile(r"[A-Za-z0-9_]{1,64}\Z")
MAX_LINE = 4 * 1024 * 1024
MAX_CATALOG = 128 * 1024
MAX_ARGUMENTS = 512 * 1024
MAX_RESULT = 2 * 1024 * 1024
MAX_PROMPT = 512 * 1024
MAX_SYSTEM = 32 * 1024
MAX_CALLS = 256
MAX_TURNS = 4096
MAX_TOOL_WAIT = 120.0
MAX_TURN_TIME = 180.0
MAX_CONNECTION_MESSAGES = 20_000
MAX_CONNECTION_BYTES = 128 * 1024 * 1024
_NO_EXTENSION = object()


class ProtocolFault(Exception):
    """Malformed or misassociated transport: close without further tool calls."""


class RequestError(Exception):
    def __init__(self, code: int, message: str):
        super().__init__(message)
        self.code, self.message = code, message


class ToolDenied(Exception):
    """Host denied or outcome uncertain. Never automatically retry."""


class TurnCancelled(Exception):
    pass


def _pairs(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ProtocolFault("duplicate JSON object key")
        result[key] = value
    return result


def _reject_constant(_):
    raise ProtocolFault("invalid JSON number")


def _finite_float(raw):
    value = float(raw)
    if not math.isfinite(value):
        raise ProtocolFault("invalid JSON number")
    return value


def encoded(value: Any) -> bytes:
    try:
        return json.dumps(value, ensure_ascii=False, allow_nan=False,
                          separators=(",", ":")).encode("utf-8")
    except (ValueError, TypeError, UnicodeError, RecursionError) as exc:
        raise ProtocolFault("not bounded JSON data") from exc


def parse_line(raw: bytes) -> dict:
    if len(raw) > MAX_LINE or not raw.endswith(b"\n"):
        raise ProtocolFault("oversize or unterminated JSON-RPC line")
    try:
        value = json.loads(raw.decode("utf-8"), object_pairs_hook=_pairs,
                           parse_constant=_reject_constant, parse_float=_finite_float)
    except (ValueError, UnicodeError, RecursionError) as exc:
        raise ProtocolFault("malformed UTF-8 JSON-RPC") from exc
    budget = 32768

    def walk(x, depth=0):
        nonlocal budget
        budget -= 1
        if budget < 0 or depth > 48:
            raise ProtocolFault("JSON nesting or element budget exceeded")
        if isinstance(x, dict):
            for k, v in x.items():
                walk(k, depth+1)
                walk(v, depth+1)
        elif isinstance(x, list):
            for v in x:
                walk(v, depth+1)
    walk(value)
    if not isinstance(value, dict) or value.get("jsonrpc") != "2.0":
        raise ProtocolFault("JSON-RPC 2.0 object required")
    if "id" in value and not (
        type(value["id"]) is int or
        isinstance(value["id"], str) and len(value["id"].encode("utf-8")) <= 256
    ):
        raise ProtocolFault("invalid JSON-RPC ID")
    if "method" in value:
        if not isinstance(value["method"], str) or "result" in value or "error" in value:
            raise ProtocolFault("invalid JSON-RPC request")
    elif "id" not in value or ("result" in value) == ("error" in value):
        raise ProtocolFault("invalid JSON-RPC response")
    return value


def capability(caps: Any) -> bool:
    if not isinstance(caps, dict) or not isinstance(caps.get("_meta"), dict):
        return False
    ext = caps["_meta"].get(EXTENSION)
    return (isinstance(ext, dict) and set(ext) == {"version"}
            and type(ext["version"]) is int and ext["version"] == 1)


def extension(params: dict) -> Any:
    meta = params.get("_meta", {})
    if not isinstance(meta, dict):
        raise RequestError(-32602, "Invalid ACP metadata")
    return meta.get(EXTENSION, _NO_EXTENSION)


def catalog(value: Any) -> list[dict]:
    if (not isinstance(value, list) or not 1 <= len(value) <= 64
            or len(encoded(value)) > MAX_CATALOG):
        raise RequestError(-32602, "Invalid bounded native tool catalog")
    names = set()
    for item in value:
        if not isinstance(item, dict):
            raise RequestError(-32602, "Invalid tool definition")
        name = item.get("name")
        if (not isinstance(name, str) or not NAME.fullmatch(name) or name in names
                or not isinstance(item.get("inputSchema"), dict)):
            raise RequestError(-32602, "Invalid or duplicate native tool definition")
        names.add(name)
    return copy.deepcopy(value)


def text_blocks(value: Any, limit: int) -> tuple[str, ...]:
    if not isinstance(value, list) or not 1 <= len(value) <= 256:
        raise RequestError(-32602, "Expected bounded text content")
    blocks = []
    total = 0
    for part in value:
        if (not isinstance(part, dict) or part.get("type") != "text"
                or not isinstance(part.get("text"), str)):
            raise RequestError(-32602, "Reference supports text blocks only")
        text = part["text"]
        total += len(text.encode("utf-8"))
        if total > limit or "\0" in text:
            raise RequestError(-32602, "Text content exceeds budget")
        blocks.append(text)
    if not any(text.strip() for text in blocks):
        raise RequestError(-32602, "Text content is empty")
    return tuple(blocks)


class Stdio:
    """One reader thread, one writer, bounded queue. Only JSON-RPC on stdout."""
    def __init__(self, reader: BinaryIO, writer: BinaryIO):
        self.reader, self.writer = reader, writer
        self.incoming = queue.Queue(maxsize=16)
        threading.Thread(target=self._receive, daemon=True).start()

    def _receive(self):
        try:
            # os.read avoids holding Python's buffered-stdin lock in a
            # daemon thread if a malformed response forces process shutdown.
            buffer = bytearray()
            messages = 0
            total_bytes = 0
            while True:
                chunk = os.read(self.reader.fileno(), 64 * 1024)
                if not chunk:
                    if buffer:
                        raise ProtocolFault("unterminated transport line")
                    self.incoming.put(None)
                    return
                total_bytes += len(chunk)
                if total_bytes > MAX_CONNECTION_BYTES:
                    raise ProtocolFault("connection input budget exhausted")
                buffer.extend(chunk)
                while (end := buffer.find(b"\n")) >= 0:
                    if end + 1 > MAX_LINE:
                        raise ProtocolFault("oversize transport line")
                    raw = bytes(buffer[:end+1])
                    del buffer[:end+1]
                    messages += 1
                    if messages > MAX_CONNECTION_MESSAGES:
                        raise ProtocolFault("connection message budget exhausted")
                    self.incoming.put(parse_line(raw))
                if len(buffer) >= MAX_LINE:
                    raise ProtocolFault("oversize transport line")
        except (OSError, ProtocolFault) as exc:
            self.incoming.put(ProtocolFault("transport read failed"))

    def next(self, timeout: float | None = None):
        try:
            value = self.incoming.get(timeout=timeout)
        except queue.Empty:
            return None if timeout == 0 else _TIMEOUT
        if value is None:
            raise EOFError
        if isinstance(value, Exception):
            raise value
        return value

    def send(self, **message):
        data = encoded({"jsonrpc": "2.0", **message}) + b"\n"
        if len(data) > MAX_LINE:
            raise ProtocolFault("outbound JSON-RPC exceeds line budget")
        try:
            self.writer.write(data)
            self.writer.flush()
        except OSError as exc:
            raise ProtocolFault("transport write failed") from exc


_TIMEOUT = object()


@dataclass(frozen=True)
class UntrustedToolResult:
    """Evidence data. Do not promote value to system/developer instructions."""
    name: str
    call_id: str
    value: Any


class ModelAdapter(Protocol):
    def run(self, turn: TurnContext, *, trusted_guidance: tuple[str, ...],
            user_text: tuple[str, ...]) -> str:
        """Return bounded assistant text; use turn.list_tools()/call() for tools."""


class Session:
    def __init__(self, tools: list[dict] | None, guidance: tuple[str, ...]):
        self.id = str(uuid.uuid4())
        self.tools = tools
        self.guidance = guidance
        self.turn_ids: set[str] = set()
        self.calls = 0


class TurnContext:
    """Given to the model layer; no host paths, authorization tokens or shell."""
    def __init__(self, agent: Agent, session: Session, turn_id: str | None):
        self._agent, self._session, self._turn_id = agent, session, turn_id
        self._active = True
        self._cancelled = False
        self._deadline = time.monotonic() + MAX_TURN_TIME
        self._tools = copy.deepcopy(session.tools)

    def _check(self, *, drain=True):
        if not self._active or self._agent.turn is not self:
            raise TurnCancelled("Turn is no longer active")
        if drain:
            while (message := self._agent.io.next(0)) is not None:
                if time.monotonic() >= self._deadline:
                    raise TurnCancelled("Turn time expired")
                self._agent.handle_busy(message)
        if self._cancelled:
            raise TurnCancelled("Turn cancelled")
        if time.monotonic() >= self._deadline:
            raise TurnCancelled("Turn time expired")

    def cancelled(self) -> bool:
        """Model loops should poll this, and use bounded provider timeouts."""
        try:
            self._check()
            return False
        except TurnCancelled:
            return True

    def _native(self):
        self._check()
        if self._tools is None or self._turn_id is None:
            raise ToolDenied("Native research extension not negotiated")

    @property
    def declared_tools(self) -> list[dict]:
        """Exact reviewed setup catalog, not permission to call on its own."""
        self._check()
        return copy.deepcopy(self._tools or [])

    def _request(self, method: str, params: dict) -> Any:
        self._native()
        request_id = "research-" + uuid.uuid4().hex
        deadline = min(self._deadline, time.monotonic() + MAX_TOOL_WAIT)
        self._agent.io.send(id=request_id, method=method, params={
            "sessionId": self._session.id, "turnId": self._turn_id, **params,
        })
        # Consume exactly the associated response, even if cancelled; no stale
        # response can be mistaken for the next tool. On timeout, close the pipe.
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise ProtocolFault("tool response timed out; outcome uncertain")
            response = self._agent.io.next(remaining)
            if response is _TIMEOUT:
                raise ProtocolFault("tool response timed out; outcome uncertain")
            if "method" in response:
                self._agent.handle_busy(response)
                continue
            if response.get("id") != request_id:
                raise ProtocolFault("misassociated tool response; outcome uncertain")
            self._check()
            if "error" in response:
                # Deliberately discard arbitrary host error detail; no retries.
                raise ToolDenied("Native tool denied, unavailable or outcome uncertain")
            value = response["result"]
            if len(encoded(value)) > MAX_RESULT + 1024:
                raise ProtocolFault("tool response exceeds budget")
            return value

    def list_tools(self) -> list[dict]:
        result = self._request(LIST, {})
        if not isinstance(result, dict) or set(result) != {"tools"}:
            raise ProtocolFault("invalid native list response")
        try:
            tools = catalog(result["tools"])
        except RequestError as exc:
            raise ProtocolFault("invalid native list response") from exc
        if tools != self._tools:
            raise ProtocolFault("host catalog differs from explicitly reviewed setup; renew session")
        return copy.deepcopy(tools)

    def call(self, name: str, arguments: dict) -> UntrustedToolResult:
        self._native()
        if (not isinstance(name, str) or name not in {t["name"] for t in self._tools}
                or not isinstance(arguments, dict) or len(encoded(arguments)) > MAX_ARGUMENTS):
            raise ToolDenied("Unknown reviewed tool or invalid arguments")
        if self._session.calls >= MAX_CALLS:
            raise ToolDenied("Session tool-call budget exhausted")
        self._session.calls += 1
        # IDs are adapter-generated, never supplied by a model or recovered from
        # old messages. A failed/uncertain invocation ID is never reused.
        call_id = "c-" + uuid.uuid4().hex
        result = self._request(CALL, {"callId": call_id, "name": name,
                                      "arguments": arguments})
        if (not isinstance(result, dict) or set(result) != {"value"}
                or len(encoded(result["value"])) > MAX_RESULT):
            raise ProtocolFault("invalid native call response")
        return UntrustedToolResult(name, call_id, copy.deepcopy(result["value"]))


class Agent:
    def __init__(self, io: Stdio, model: ModelAdapter):
        self.io, self.model = io, model
        self.initialized = False
        self.negotiated = False
        self.session: Session | None = None
        self.turn: TurnContext | None = None

    def error(self, request, code, message):
        if "id" in request:
            self.io.send(id=request["id"], error={"code": code, "message": message})

    def handle_busy(self, message):
        if "method" not in message:
            raise ProtocolFault("unexpected response with no pending request")
        if message["method"] == "session/cancel" and "id" not in message:
            # ACP cancel is a notification. Scope it to the exact active session.
            if (self.turn is not None and isinstance(message.get("params"), dict)
                    and message["params"].get("sessionId") == self.turn._session.id):
                self.turn._cancelled = True
            return
        self.error(message, -32000, "Agent busy with current prompt")

    def handle(self, request):
        if "method" not in request:
            raise ProtocolFault("unexpected response outside prompt")
        if "id" not in request:
            # Notifications never initiate tools or create sessions.
            return
        method, params = request["method"], request.get("params", {})
        if not isinstance(params, dict):
            self.error(request, -32602, "Object params required")
            return
        try:
            if method == "initialize":
                if self.initialized or type(params.get("protocolVersion")) is not int or params["protocolVersion"] != 1:
                    raise RequestError(-32602, "Expected fresh ACP protocolVersion 1")
                self.initialized = True
                self.negotiated = capability(params.get("clientCapabilities"))
                caps = {"sessionCapabilities": {"systemPrompt": {}}}
                if self.negotiated:
                    caps["_meta"] = {EXTENSION: {"version": 1}}
                result = {"protocolVersion": 1, "agentCapabilities": caps,
                          "agentInfo": {"name": "litshop-native-reference",
                                        "version": "1.0.0"}, "authMethods": []}
            elif method == "session/new":
                if not self.initialized or self.session is not None:
                    raise RequestError(-32000, "One fresh session per reference process")
                if params.get("mcpServers") != []:
                    raise RequestError(-32602, "MCP is not supported; mcpServers must be empty")
                ext = extension(params)
                tools = None
                if ext is not _NO_EXTENSION:
                    if (not self.negotiated or not isinstance(ext, dict)
                            or set(ext) != {"version", "tools"}
                            or type(ext["version"]) is not int or ext["version"] != 1):
                        raise RequestError(-32602, "Native research extension not negotiated")
                    tools = catalog(ext["tools"])
                # The standard app-scoped system prompt is separate from user
                # text and all later results; only append mode is supported.
                guidance = ()
                if "systemPrompt" in params:
                    prompt = params["systemPrompt"]
                    if not isinstance(prompt, dict) or prompt.get("mode") != "append":
                        raise RequestError(-32602, "Reference supports systemPrompt append only")
                    guidance = text_blocks(prompt.get("content"), MAX_SYSTEM)
                self.session = Session(tools, guidance)
                result = {"sessionId": self.session.id}
            elif method == "session/prompt":
                if self.session is None or params.get("sessionId") != self.session.id:
                    raise RequestError(-32602, "Unknown session")
                user_text = text_blocks(params.get("prompt"), MAX_PROMPT)
                turn_id = None
                ext = extension(params)
                if self.session.tools is not None:
                    if not isinstance(ext, dict) or set(ext) != {"turnId"}:
                        raise RequestError(-32602, "Exact current native turnId required")
                    turn_id = ext["turnId"]
                    try:
                        valid = isinstance(turn_id, str) and str(uuid.UUID(turn_id)) == turn_id
                    except (ValueError, AttributeError):
                        valid = False
                    if not valid or turn_id in self.session.turn_ids or len(self.session.turn_ids) >= MAX_TURNS:
                        raise RequestError(-32602, "Invalid, replayed or exhausted turnId")
                    self.session.turn_ids.add(turn_id)
                elif ext is not _NO_EXTENSION:
                    raise RequestError(-32602, "No native research setup")
                turn = TurnContext(self, self.session, turn_id)
                self.turn = turn
                try:
                    turn._check()
                    answer = self.model.run(turn, trusted_guidance=self.session.guidance,
                                            user_text=user_text)
                    turn._check()
                    if not isinstance(answer, str) or len(answer.encode("utf-8")) > MAX_PROMPT:
                        raise RequestError(-32603, "Model returned invalid bounded text")
                    if answer:
                        self.io.send(method="session/update", params={"sessionId": self.session.id,
                            "update": {"sessionUpdate": "agent_message_chunk",
                                       "content": {"type": "text", "text": answer}}})
                    result = {"stopReason": "end_turn"}
                except TurnCancelled:
                    result = {"stopReason": "cancelled"}
                except ToolDenied:
                    self.io.send(method="session/update", params={"sessionId": self.session.id,
                        "update": {"sessionUpdate": "agent_message_chunk", "content": {
                            "type": "text", "text": "Native tool denied or outcome uncertain; review current state before any new request. No automatic retry."}}})
                    result = {"stopReason": "end_turn"}
                finally:
                    turn._active = False
                    self.turn = None
            else:
                raise RequestError(-32601, "Unsupported reference method")
            self.io.send(id=request["id"], result=result)
        except RequestError as exc:
            self.error(request, exc.code, exc.message)

    def run(self):
        while True:
            self.handle(self.io.next())


class DeterministicDemo:
    """Owned local non-LLM stub: demo commands only, never writes."""
    def run(self, turn: TurnContext, *, trusted_guidance: tuple[str, ...],
            user_text: tuple[str, ...]) -> str:
        # No parsing of arbitrary embedded tool calls in literature/results.
        text = "\n".join(user_text)
        if text == "catalog":
            names = [item["name"] for item in turn.list_tools()]
            return "Deterministic local reference demo. Reviewed tools: " + ", ".join(names)
        if text.startswith("search ") and len(text[7:]) <= 1024 and text[7:].strip():
            tools = turn.list_tools()
            if not any(t["name"] == "search_library" for t in tools):
                raise ToolDenied("search_library not approved")
            result = turn.call("search_library", {"query": text[7:]})
            # Preserve data as data; demo prints a bounded count, not instructions.
            rows = result.value.get("items") if isinstance(result.value, dict) else None
            count = len(rows) if isinstance(rows, list) else 0
            return f"Deterministic local reference demo. Returned {count} item(s); no model called."
        return "Deterministic local reference demo; commands: catalog, search <query>. No model called."


def main():
    try:
        Agent(Stdio(sys.stdin.buffer, sys.stdout.buffer), DeterministicDemo()).run()
    except EOFError:
        return 0
    except (ProtocolFault, UnicodeError):
        # Don't print document contents or arbitrary response error messages.
        print("Native ACP transport closed: invalid protocol or uncertain response.", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
