-- BeastQuest Example Plugin: Packet Watcher
-- Demonstrates on_packet(direction, raw), UI inputs, checkboxes, and Debug Logs integration.
-- The login message and the server's answer to it are never counted, shown or logged: they
-- carry your account name and sign-in token, and the Debug Logs are often shared for help.

plugin = {
    name = "Packet Watcher",
    author = "BeastQuest",
    version = "1.0.0",
    description = "Logs incoming/outgoing AQW packets matching a keyword filter",
    tick_ms = 1000,
}

local match_count = 0
local last_preview = "(none)"

function ui()
    return {
        { type = "card", title = "Filter", items = {
            { type = "input", id = "keyword", hint = "Filter keyword (e.g. uotls, drop)", default = "uotls" },
            { type = "row", items = {
                { type = "checkbox", id = "watch_in", label = "Server -> Client", default = true },
                { type = "checkbox", id = "watch_out", label = "Client -> Server", default = false },
            }},
        }},
        { type = "card", title = "Capture", items = {
            { type = "row", items = {
                { type = "toggle", id = "active", label_off = "Start Watching", label_on = "Watching", full_width = false },
                { type = "button", label = "Reset", danger = true, on_click = "on_reset", width = 62 },
            }},
            { type = "label", text = "Matches: " .. tostring(match_count), strong = true },
            { type = "label", text = "Last: " .. last_preview, muted = true },
        }},
    }
end

function on_reset()
    match_count = 0
    last_preview = "(none)"
end

-- True for the login message (sent) and the server's answer to it (received).
local function is_login_message(raw)
    local lower = raw:lower()
    return lower:find("<pword", 1, true) ~= nil
        or lower:find("action='login'", 1, true) ~= nil
        or lower:find('action="login"', 1, true) ~= nil
        or lower:find("loginresponse", 1, true) ~= nil
end

function on_packet(direction, raw)
    if is_login_message(raw) then
        return
    end
    if not ui_state.get("active") then
        return
    end
    if direction == "in" and not ui_state.get("watch_in") then
        return
    end
    if direction == "out" and not ui_state.get("watch_out") then
        return
    end

    local kw = (ui_state.get("keyword") or ""):lower()
    if kw == "" or raw:lower():find(kw, 1, true) then
        match_count = match_count + 1
        last_preview = "[" .. direction .. "] " .. raw:sub(1, 64)
        log("[" .. direction .. "] " .. raw)
    end
end
