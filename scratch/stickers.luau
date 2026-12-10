--!strict
-- An extension that adds a control to the toolbar, "➕ Sticker…", which asks for a sticker in a
-- dialog of fields, and a panel on the right listing the stickers made, each drawn in a little
-- scene of its own. Extensions > Clear Stickers takes them all away.

local scratchetti = require("@scratchetti")

local COLORS: { [string]: string } = {
    gold = "#f2c14e",
    coral = "#f78154",
    sky = "#4d9de0",
    mint = "#7bc950",
}

type Sticker = { text: string, scale: number, color: string, bob: boolean }

local stickers: { Sticker } = {}

local function draw_sticker(sticker: Sticker, gfx: scratchetti.Gfx, frame: scratchetti.SceneFrame)
    local width, height = frame.width, frame.height
    local text_width, text_height = gfx:measure(sticker.text, sticker.scale)
    local pill_width = math.min(text_width + 24, width - 8)
    local pill_height = text_height + 12
    local x = (width - pill_width) / 2
    local y = (height - pill_height) / 2
    if sticker.bob then
        y += math.sin(frame.time * 4) * 3
    end
    local radius = pill_height / 2
    gfx:clear("#262c36")
    gfx:fill_rect(x + radius, y, pill_width - radius * 2, pill_height, sticker.color)
    gfx:fill_circle(x + radius, y + radius, radius, sticker.color)
    gfx:fill_circle(x + pill_width - radius, y + radius, radius, sticker.color)
    gfx:text(sticker.text, (width - text_width) / 2, y + 6, "#14181f", sticker.scale)
end

return function(app: scratchetti.App)
    -- Typed, as fields of different kinds aren't alike enough for Luau to work out alone.
    local fields: { scratchetti.Field } = {
        { key = "text", label = "Text", value = "hello", hint = "Words on the sticker" },
        { key = "scale", label = "Size", value = 2, min = 1, max = 4, step = 1 },
        { key = "color", label = "Color", choices = { "gold", "coral", "sky", "mint" } },
        { key = "bob", label = "Bob up and down", value = true },
    }

    local function new_sticker()
        app.prompt({
            title = "New Sticker",
            message = "What should it say?",
            fields = fields,
            submit = "Add Sticker",
            validate = function(values)
                if values.text == "" then
                    return "A sticker needs something to say."
                end
                return nil
            end,
        }, function(values)
            table.insert(stickers, {
                text = values.text,
                scale = values.scale,
                color = COLORS[values.color],
                bob = values.bob,
            })
            print(`Added a sticker saying "{values.text}"`)
        end)
    end

    app.toolbar(function(ui: Ui)
        if ui:button("➕ Sticker…", { hover = "Make a sticker" }) then
            new_sticker()
        end
    end)

    app.command("Clear Stickers", function()
        table.clear(stickers)
    end)

    app.panel("stickers", {
        title = "Stickers",
        side = "right",
        size = 240,
        gui = function(ui: Ui)
            if #stickers == 0 then
                ui:label("No stickers yet: press ➕ Sticker… in the toolbar.")
                return
            end
            ui:scroll(function(ui)
                for i, sticker in stickers do
                    local options = { label = `Sticker {i}`, height = 20 + 10 * sticker.scale }
                    app.scene(ui, options, function(gfx, frame)
                        draw_sticker(sticker, gfx, frame)
                    end)
                end
            end)
        end,
    })
end
