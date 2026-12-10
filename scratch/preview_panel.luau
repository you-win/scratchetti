--!strict
-- An extension that adds a panel along the bottom named "preview", for other scripts to fill:
-- bouncing_balls.luau paints a scene in it. Run this one, then that one.

local scratchetti = require("@scratchetti")

return function(app: scratchetti.App)
    app.panel("preview", {
        title = "Preview",
        side = "bottom",
        size = 280,
        gui = function(ui: Ui)
            ui:small('Scripts add to this panel with app.add("preview", function(ui) ... end).')
        end,
    })
end
