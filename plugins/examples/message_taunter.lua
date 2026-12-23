-- BeastQuest Example Plugin: Message Taunter
-- Install via: Plugins -> Plugin Manager -> Browse & Load...
--
-- Watches incoming "ct" combat animation messages (like Maid's Special Anims),
-- counts matching occurrences, and executes skill 5 on Odd or Even counts.
-- Automatically resets the counter when the player changes cells.

plugin = {
    name = "Message Taunter",
    author = "BeastQuest",
    version = "1.1.0",
    description = "Triggers skill 5 on Odd/Even special anims message counts; resets on cell change",
    tick_ms = 200,
}

local msg_count = 0
local last_cell = ""
local last_map = ""
local last_match = "(none)"
local status_text = "Idle"

local function sync_cell()
    if not player.is_logged_in() then
        return
    end
    local cell = player.cell() or ""
    local map = player.map() or ""
    if (last_cell ~= "" and cell ~= last_cell) or (last_map ~= "" and map ~= last_map) then
        if msg_count ~= 0 then
            msg_count = 0
            status_text = "Cell changed (" .. cell .. ") - counter reset"
            log(status_text)
        end
    end
    last_cell = cell
    last_map = map
end

local function parse_triggers(raw_text)
    local triggers = {}
    for part in (raw_text or ""):gmatch("[^,]+") do
        local trimmed = part:match("^%s*(.-)%s*$"):lower()
        if trimmed ~= "" then
            triggers[#triggers + 1] = trimmed
        end
    end
    return triggers
end

local function extract_anim_messages(raw)
    local messages = {}
    local _, arr_open = raw:find('"anims"%s*:%s*%[')
    if not arr_open then
        return messages
    end

    -- Find the matching ']' of the anims array (ignoring brackets inside strings)
    local len = #raw
    local depth = 1
    local in_str = false
    local i = arr_open + 1
    local arr_end = len
    while i <= len and depth > 0 do
        local ch = raw:sub(i, i)
        if ch == "\\" and in_str then
            i = i + 2
        elseif ch == '"' then
            in_str = not in_str
            i = i + 1
        elseif not in_str then
            if ch == "[" then
                depth = depth + 1
            elseif ch == "]" then
                depth = depth - 1
                if depth == 0 then
                    arr_end = i
                    break
                end
            end
            i = i + 1
        else
            i = i + 1
        end
    end

    local anims_slice = raw:sub(arr_open, arr_end)
    local pos = 1
    local slice_len = #anims_slice
    while pos <= slice_len do
        local key_start, key_end = anims_slice:find('"msg"%s*:%s*"', pos)
        if not key_start then
            break
        end
        local j = key_end + 1
        local chars = {}
        while j <= slice_len do
            local ch = anims_slice:sub(j, j)
            if ch == "\\" and j < slice_len then
                chars[#chars + 1] = anims_slice:sub(j + 1, j + 1)
                j = j + 2
            elseif ch == '"' then
                break
            else
                chars[#chars + 1] = ch
                j = j + 1
            end
        end
        messages[#messages + 1] = table.concat(chars)
        pos = j + 1
    end
    return messages
end

local function matches_any(msg_lower, triggers)
    for _, trigger in ipairs(triggers) do
        if msg_lower:find(trigger, 1, true) then
            return true
        end
    end
    return false
end

local function is_mode_match(count, mode)
    if mode == "Odd" then
        return (count % 2) == 1
    elseif mode == "Even" then
        return (count % 2) == 0
    end
    return true
end

local function equip_configured_potion()
    if not player.is_logged_in() then
        status_text = "Not logged in"
        return false
    end
    local potion = (ui_state.get("potion_name") or ""):match("^%s*(.-)%s*$")
    if potion == "" then
        return true
    end
    if not player.is_equipped(potion) then
        player.equip_potion(potion)
        log("Equipped potion/scroll: " .. potion)
    end
    return true
end

local function get_trigger_mode()
    local mode = ui_state.get("trigger_mode")
    if mode == "All" or mode == "Odd" or mode == "Even" then
        return mode
    end
    return "All"
end

function ui()
    local mode = get_trigger_mode()

    return {
        {
            type = "card",
            title = "Setup",
            items = {
                { type = "label", text = "Scroll / Potion:", muted = true },
                {
                    type = "row",
                    items = {
                        {
                            type = "input",
                            id = "potion_name",
                            hint = "Scroll of Enrage",
                            default = "Scroll of Enrage",
                            width = 186
                        },
                        { type = "button", label = "Equip", primary = true, on_click = "on_equip_potion", width = 62 },
                    }
                },
                { type = "label", text = "Catch Text (comma-separated):", muted = true },
                { type = "input", id = "trigger_text", hint = "e.g. prepares, truth, listen", default = "" },
                {
                    type = "segmented",
                    id = "trigger_mode",
                    options = { "All", "Odd", "Even" },
                    default = "All",
                    on_change = "on_mode_changed"
                },
            }
        },
        {
            type = "card",
            title = "Control",
            items = {
                {
                    type = "row",
                    items = {
                        {
                            type = "toggle",
                            id = "enabled",
                            label_off = "Start Taunter",
                            label_on = "Taunter: ON",
                            default = false,
                            on_change = "on_toggle_enabled",
                            full_width = false
                        },
                        {
                            type = "toggle",
                            id = "auto_attack",
                            label_off = "Auto Attack",
                            label_on = "Auto Attack: ON",
                            default = false,
                            on_change = "on_toggle_auto_attack",
                            full_width = false
                        },
                    }
                },
                { type = "separator" },
                { type = "label", text = "Count: " .. tostring(msg_count) .. " (" .. mode .. " mode)", strong = true },
                { type = "label", text = "Cell: " .. (last_cell ~= "" and last_cell or "-"), muted = true },
                { type = "label", text = "Last Match: " .. last_match, muted = true },
                { type = "label", text = "Status: " .. status_text, muted = true },
                { type = "button", label = "Reset", danger = true, on_click = "on_reset", width = 40 },
            }
        },
    }
end

function on_equip_potion()
    if not equip_configured_potion() then
        return
    end
    local potion = (ui_state.get("potion_name") or ""):match("^%s*(.-)%s*$")
    if potion ~= "" then
        status_text = "Equipped: " .. potion
    end
end

function on_toggle_enabled(enabled)
    if enabled then
        if not player.is_logged_in() then
            ui_state.set("enabled", false)
            status_text = "Not logged in"
            return
        end
        equip_configured_potion()
        msg_count = 0
        last_cell = player.cell() or ""
        last_map = player.map() or ""
        status_text = "Watching anims messages..."
        log("Enabled in cell: " .. last_cell)
    else
        status_text = "Stopped"
    end
end

function on_mode_changed(mode)
    status_text = "Switched to " .. tostring(mode) .. " mode"
end

function on_toggle_auto_attack(enabled)
    if enabled and not player.is_logged_in() then
        ui_state.set("auto_attack", false)
        status_text = "Not logged in"
        return
    end
    player.set_auto_attack(enabled)
    local active = player.is_auto_attack()
    ui_state.set("auto_attack", active)
    status_text = active and "Auto Attack enabled" or "Auto Attack disabled"
    log(status_text)
end

function on_reset()
    msg_count = 0
    last_match = "(none)"
    if player.is_logged_in() then
        last_cell = player.cell() or ""
        last_map = player.map() or ""
    end
    status_text = "Counter reset"
    log("Counter manually reset")
end

function on_tick()
    local aa_active = player.is_auto_attack()
    if ui_state.get("auto_attack") ~= aa_active then
        ui_state.set("auto_attack", aa_active)
    end
    if not ui_state.get("enabled") then
        return
    end
    if not player.is_logged_in() then
        ui_state.set("enabled", false)
        status_text = "Disconnected"
        return
    end
    sync_cell()
end

function on_packet(direction, raw)
    if direction ~= "in" or not ui_state.get("enabled") then
        return
    end
    if not player.is_logged_in() then
        return
    end
    if not raw:find('"ct"', 1, true) or not raw:find('"anims"', 1, true) then
        return
    end

    local triggers = parse_triggers(ui_state.get("trigger_text"))
    if #triggers == 0 then
        return
    end

    sync_cell()

    local messages = extract_anim_messages(raw)
    if #messages == 0 then
        return
    end

    local mode = get_trigger_mode()

    for _, msg in ipairs(messages) do
        if matches_any(msg:lower(), triggers) then
            msg_count = msg_count + 1
            last_match = msg
            if is_mode_match(msg_count, mode) then
                player.force_use_skill("5")
                local ts = os and os.date and os.date("%H:%M:%S") or "00:00:00"
                status_text = "Executed skill 5 (#" .. tostring(msg_count) .. " - " .. mode .. ")"
                log("[" .. ts .. "] " .. status_text .. " | msg: " .. msg)
            else
                status_text = "Skipped (#" .. tostring(msg_count) .. " - waiting " .. mode .. ")"
                log(status_text .. " | msg: " .. msg)
            end
        end
    end
end
