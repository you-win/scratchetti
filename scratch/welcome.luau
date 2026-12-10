--!strict
-- Welcome to scratchetti, a Luau scratchpad whose scripts can extend it.
--
-- Press ▶ Run, or Ctrl+Enter, to run the script shown. What it prints shows in Output, and so
-- does what it returns. Change the numbers below and run it again.

local function fib(n: number): number
    if n < 2 then
        return n
    end
    return fib(n - 1) + fib(n - 2)
end

for i = 1, 10 do
    print(`fib({i}) = {fib(i)}`)
end

-- A script that returns a function is an extension: scratchetti calls the function with `app`,
-- the API for adding to its interface, and keeps it running, loading it again whenever it's
-- saved. Run preview_panel.luau, then bouncing_balls.luau, then stickers.luau to see some, or
-- demo.luau to run all three at once. Help > Extension API lists all that `app` can do.

return fib(20)
