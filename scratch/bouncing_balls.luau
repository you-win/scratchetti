--!strict
-- An extension that paints a scene in the "preview" panel, which preview_panel.luau adds: balls
-- bouncing, 60 frames a second. Click in it to throw another. The scene shows once the panel
-- is there, whichever script runs first.

local scratchetti = require("@scratchetti")

local WIDTH, HEIGHT = 320, 180
local GRAVITY = 400
local COLORS = { "#f2c14e", "#f78154", "#4d9de0", "#7bc950", "#e15a97" }

type Ball = { x: number, y: number, vx: number, vy: number, radius: number, color: string }

local balls: { Ball } = {}

-- Numbers from a seed of our own, so every run starts the same.
local seed = 7
local function random(): number
    seed = (seed * 1103515245 + 12345) % 2147483648
    return seed / 2147483648
end

local function throw(x: number, y: number)
    table.insert(balls, {
        x = x,
        y = y,
        vx = (random() - 0.5) * 240,
        vy = -100 - random() * 150,
        radius = 4 + random() * 8,
        color = COLORS[#balls % #COLORS + 1],
    })
end

for _ = 1, 6 do
    throw(WIDTH / 2, HEIGHT / 3)
end

local function step(dt: number)
    for _, ball in balls do
        ball.vy += GRAVITY * dt
        ball.x += ball.vx * dt
        ball.y += ball.vy * dt
        if ball.x < ball.radius then
            ball.x = ball.radius
            ball.vx = math.abs(ball.vx)
        elseif ball.x > WIDTH - ball.radius then
            ball.x = WIDTH - ball.radius
            ball.vx = -math.abs(ball.vx)
        end
        if ball.y > HEIGHT - ball.radius then
            ball.y = HEIGHT - ball.radius
            -- Each bounce loses a little, but never so much that they stop.
            ball.vy = -math.max(math.abs(ball.vy) * 0.92, 160)
        end
    end
end

local function draw(gfx: scratchetti.Gfx, frame: scratchetti.SceneFrame)
    if frame.clicked and frame.x and frame.y then
        throw(frame.x, frame.y)
    end
    -- A frame that took long, as one after a pause does, moves them only so far.
    step(math.min(frame.dt, 1 / 20))

    gfx:clear("#14181f")
    for x = 0, WIDTH, 20 do
        gfx:line(x, 0, x, HEIGHT, "#1c222b")
    end
    for y = 0, HEIGHT, 20 do
        gfx:line(0, y, WIDTH, y, "#1c222b")
    end
    for _, ball in balls do
        gfx:fill_circle(ball.x, HEIGHT - 2, ball.radius * 0.8, "#0b0e12")
        gfx:fill_circle(ball.x, ball.y, ball.radius, ball.color)
    end
    local fps = if frame.dt > 0 then math.floor(1 / frame.dt + 0.5) else 0
    gfx:text(`{#balls} balls, {fps} fps. Click to throw one.`, 4, 4, "#8a93a0")
end

return function(app: scratchetti.App)
    app.add("preview", function(ui: Ui)
        app.scene(ui, {
            label = "Bouncing balls",
            resolution = { width = WIDTH, height = HEIGHT },
        }, draw)
    end)
end
