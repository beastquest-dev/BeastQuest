-- BeastQuest Example Plugin: Silencer
-- Install via: Plugins -> Plugin Manager -> Browse & Load...

plugin = {
    name = "Silencer",
    author = "Froztt13",
    version = "1.1.0",
    description = "Brainless Ultra Speaker preparation & auto-taunt loop",
    tick_ms = 500,
}

local status_text = "100% brainless"

function ui()
    return {
        {
            type = "card",
            title = "Preparation",
            items = {
                {
                    type = "row",
                    items = {
                        {
                            type = "input",
                            id = "map",
                            hint = "ultraspeaker-9099",
                            default = "ultraspeaker-9099",
                            width = 175
                        },
                        { type = "button", label = "Join", primary = true, on_click = "on_join", width = 56 },
                    }
                },
            }
        },
        {
            type = "card",
            title = "Silencer Loop",
            items = {
                {
                    type = "toggle",
                    id = "enabled",
                    label_off = "Enable Silencer",
                    label_on = "Silencer: ON",
                    on_change = "on_toggle",
                    full_width = true
                },
                { type = "label", text = "Status: " .. status_text, muted = true },
            }
        },
    }
end

function on_join()
    if not player.is_logged_in() then
        status_text = "Not logged in"
        return
    end
    local map = ui_state.get("map") or "ultraspeaker-9099"
    status_text = "Unlocking & joining..."
    packet.send_client('{"t":"xt","b":{"r":-1,"o":{"cmd":"updateQuest","iValue":21,"iIndex":488}}}')
    sleep(500)
    player.join_map(map, "Boss", "Left")
    sleep(1000)
    player.equip_potion("Scroll of Enrage")
    sleep(1000)
    player.accept_quest(9173)
    for _ = 1, 20 do
        if player.map():lower() == "ultraspeaker" or not player.is_logged_in() then
            break
        end
        sleep(500)
    end
    if player.cell() == "Boss" then
        player.set_spawn_point()
    end
    status_text = "Ready at ultraspeaker"
    log("Joined " .. map)
end

function on_toggle(enabled)
    if enabled then
        if not player.is_logged_in() then
            ui_state.set("enabled", false)
            status_text = "Not logged in"
            return
        end
        if player.cell() == "Boss" then
            player.set_spawn_point()
        end
        options.set_infinite_range(false)
        sleep(500)
        options.set_infinite_range(true)
        player.set_auto_attack(true)
        status_text = "[" .. player.username() .. "] - " .. player.class_name()
        log("Enabled: " .. status_text)
    else
        player.set_auto_attack(false)
        status_text = "Stopped"
    end
end

function on_unload()
    if ui_state.get("enabled") then
        player.set_auto_attack(false)
    end
end

function on_tick()
    if not ui_state.get("enabled") then
        return
    end

    if not player.is_logged_in() then
        ui_state.set("enabled", false)
        player.set_auto_attack(false)
        status_text = "Disconnected"
        return
    end

    local x, _ = player.position()
    if x ~= 100 then
        player.walk_to(100, 321)
    end

    if not player.is_auto_attack() then
        player.set_auto_attack(true)
    end

    if player.get_aura(false, "Focus") < 1 and player.get_aura(true, "Stasis") < 1 and player.skill_available("5") == 0 then
        player.set_auto_attack(false)
        sleep(500)
        player.force_use_skill("5")
        player.set_auto_attack(true)
    end
end
