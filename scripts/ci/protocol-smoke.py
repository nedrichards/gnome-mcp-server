"""Exercise MCP over stdio without desktop or system bus access."""

import json
import os
import select
import subprocess
import sys
from contextlib import contextmanager
from pathlib import Path
from tempfile import TemporaryDirectory

binary = str(Path(sys.argv[1]).resolve())
env = {
    **os.environ,
    "DBUS_SESSION_BUS_ADDRESS": "unix:path=/nonexistent-mcp-fixture-bus",
    "DBUS_SYSTEM_BUS_ADDRESS": "unix:path=/nonexistent-mcp-fixture-bus",
    "XDG_CONFIG_HOME": "/nonexistent-mcp-fixture-config",
    "XDG_CONFIG_DIRS": "/nonexistent-mcp-fixture-config",
}
meta = {
    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
    "io.modelcontextprotocol/clientCapabilities": {},
}
discovery_params = {"_meta": meta}


@contextmanager
def session(cwd=None):
    child = subprocess.Popen(
        [binary], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        encoding="utf-8", env=env, cwd=cwd,
    )
    try:
        yield child
        child.stdin.close()
        assert child.wait(timeout=8) == 0
        assert not child.stdout.read()
    finally:
        if child.poll() is None:
            child.kill()
            child.wait(timeout=8)


def write(child, value):
    child.stdin.write(json.dumps({"jsonrpc": "2.0", **value}) + "\n")
    child.stdin.flush()


def request(child, request_id, method, params=None):
    data = {"id": request_id, "method": method}
    if params is not None:
        data["params"] = params
    write(child, data)
    assert select.select([child.stdout], [], [], 8)[0], f"Timed out on {method}"
    line = child.stdout.readline()
    assert line, f"No response to {method}"
    response = json.loads(line)
    assert response["jsonrpc"] == "2.0" and response["id"] == request_id, response
    return response


with session() as modern:
    discovery = request(modern, "discover", "server/discover", discovery_params)["result"]
    assert discovery["supportedVersions"] == ["2026-07-28"], discovery
    assert discovery["resultType"] == "complete", discovery
    assert discovery["_meta"]["io.modelcontextprotocol/serverInfo"]["name"] == "gnome-mcp-server"
    listing = request(modern, 2, "tools/list", discovery_params)["result"]
    assert listing["resultType"] == "complete", listing
    assert listing["ttlMs"] == 0 and listing["cacheScope"] == "private", listing
    assert listing["_meta"]["io.modelcontextprotocol/serverInfo"]["name"] == "gnome-mcp-server"
    names = {tool["name"] for tool in listing["tools"]}
    assert {"get_power_status", "pick_color", "ping", "cleanup_screenshots"} <= names
    assert {"set_power_profile", "set_brightness", "lock_session"}.isdisjoint(names), listing
    assert {"desktop_input", "gnome_search", "get_enabled", "set_enabled"}.isdisjoint(names), listing
    power = next(tool for tool in listing["tools"] if tool["name"] == "get_power_status")
    assert power["outputSchema"]["type"] == "object", power
    assert power["annotations"]["readOnlyHint"] is True, power
    error = request(modern, 3, "resources/read", {"uri": "gnome://unknown", **discovery_params})
    assert error["error"]["code"] == -32602, error
    error = request(modern, 4, "tools/list")
    assert error["error"]["code"] == -32602, error
    failure = request(modern, 5, "tools/call", {"name": "get_power_status", **discovery_params})["result"]
    assert failure["resultType"] == "complete" and failure["isError"] is True, failure
    assert json.loads(failure["content"][0]["text"])["success"] is False, failure
    assert "structuredContent" not in failure, failure
    picker = request(modern, 6, "tools/call", {"name": "pick_color", **discovery_params})["result"]
    assert picker["isError"] is True, picker
    assert "color picker portal" in json.loads(picker["content"][0]["text"])["error"]
    disabled = request(modern, 7, "tools/call", {
        "name": "set_power_profile", "arguments": {"profile": "balanced"}, **discovery_params,
    })
    assert disabled["error"]["code"] == -32602, disabled
    for index, (name, arguments) in enumerate([
        ("send_notification", {"summary": "Fixture", "body": "", "delay_seconds": 301}),
        ("cleanup_screenshots", {"path": "/tmp"}),
    ], 8):
        invalid = request(modern, index, "tools/call", {
            "name": name, "arguments": arguments, **discovery_params,
        })
        assert invalid["error"]["code"] == -32602, invalid

with TemporaryDirectory() as config_dir:
    config = Path(config_dir) / "gnome-mcp-config.json"
    config.write_text('{"tools":{"desktop_input":{},"extension_controls":{},"gnome_search":{}}}')
    with session(cwd=config_dir) as controls:
        listing = request(controls, 1, "tools/list", discovery_params)["result"]
        assert {tool["name"] for tool in listing["tools"]} == {
            "desktop_input", "get_enabled", "set_enabled", "gnome_search",
        }, listing
        for index, (name, arguments) in enumerate([
            ("desktop_input", {"action": "start"}),
            ("desktop_input", {"action": "key_combo", "modifiers": ["ctrl", "ctrl"], "key": "a"}),
            ("desktop_input", {"action": "type_text", "text": "first\nsecond"}),
            ("set_enabled", {"enabled": True, "uuid": "another-extension"}),
            ("gnome_search", {"query": " "}),
        ], 2):
            invalid = request(controls, index, "tools/call", {
                "name": name, "arguments": arguments, **discovery_params,
            })
            assert invalid["error"]["code"] == -32602, invalid

with TemporaryDirectory() as config_dir:
    config = Path(config_dir) / "gnome-mcp-config.json"
    tools = {"set_power_profile", "set_brightness", "lock_session"}
    config.write_text(json.dumps({"tools": dict.fromkeys(tools, {})}))
    with session(cwd=config_dir) as settings:
        listing = request(settings, 1, "tools/list", discovery_params)["result"]
        assert {tool["name"] for tool in listing["tools"]} == tools, listing
        for index, (name, arguments) in enumerate([
            ("set_power_profile", {"profile": "fast"}),
            ("set_brightness", {"connector": "eDP-1", "percent": 101}),
            ("lock_session", {"session": "another-session"}),
        ], 2):
            call = {"name": name, "arguments": arguments, **discovery_params}
            invalid = request(settings, index, "tools/call", call)
            assert invalid["error"]["code"] == -32602, invalid

with session() as direct:
    for version in ("2024-11-05", "2027-01-01"):
        unsupported = {"_meta": {**meta, "io.modelcontextprotocol/protocolVersion": version}}
        error = request(direct, 1, "resources/list", unsupported)
        assert error["error"]["code"] == -32022, error
    result = request(direct, 2, "resources/list", discovery_params)["result"]
    assert result["resultType"] == "complete" and result["cacheScope"] == "private", result
    assert "gnome://calendar/events" in {item["uri"] for item in result["resources"]}
    templates = request(direct, 3, "resources/templates/list", discovery_params)["result"]
    assert templates["resultType"] == "complete" and templates["resourceTemplates"] == [], templates
    assert templates["ttlMs"] == 0 and templates["cacheScope"] == "private", templates

with TemporaryDirectory() as config_dir:
    config = Path(config_dir) / "gnome-mcp-config.json"
    config.write_text('{"tools":{"find_events":{},"find_tasks":{},"find_contacts":{}}}')
    with session(cwd=config_dir) as calendar:
        listing = request(calendar, 1, "tools/list", discovery_params)["result"]
        assert {tool["name"] for tool in listing["tools"]} == {
            "find_events", "find_tasks", "find_contacts"
        }, listing
        call = {"name": "find_events", **discovery_params}
        invalid = request(calendar, 2, "tools/call", call)
        assert invalid["error"]["code"] == -32602, invalid
        call["arguments"] = {
            "calendar": "Fixture",
            "start": "2024-11-03T00:00:00-04:00",
            "end": "2024-11-04T00:00:00-05:00",
        }
        result = request(calendar, 3, "tools/call", call)["result"]
        assert result["isError"] is True, result
        assert "Evolution Data Server" in json.loads(result["content"][0]["text"])["error"]
        task_query = {"name": "find_tasks", "arguments": {"task_list": "Fixture", "status": "open"},
                      **discovery_params}
        tasks = request(calendar, 4, "tools/call", task_query)["result"]
        assert tasks["isError"] is True, tasks
        assert "Evolution Data Server" in json.loads(tasks["content"][0]["text"])["error"]
        contact_call = {"name": "find_contacts",
                        "arguments": {"address_book": "*", "query": "Fixture"},
                        **discovery_params}
        invalid = request(calendar, 5, "tools/call", contact_call)
        assert invalid["error"]["code"] == -32602, invalid
        contact_call["arguments"]["address_book"] = "Personal"
        contacts = request(calendar, 6, "tools/call", contact_call)["result"]
        assert contacts["isError"] is True, contacts
        assert "Evolution Data Server" in json.loads(contacts["content"][0]["text"])["error"]

print("MCP_PROTOCOL_SMOKE_PASS: modern discovery and direct startup, metadata checks, error mapping, and clean EOF")
