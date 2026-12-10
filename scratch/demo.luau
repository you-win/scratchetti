--!strict
-- An extension that runs others, then stops itself: the preview panel, the bouncing balls
-- painted in it, and the stickers. app.run runs a script as Run does, loading it again if it's
-- running already.

local scratchetti = require("@scratchetti")

return function(app: scratchetti.App)
    app.run("preview_panel.luau")
    app.run("bouncing_balls.luau")
    app.run("stickers.luau")
    app.stop()
end
