-- 参加・退出イベント、store、独自タブの例。
local MAX = 500
local log = mcsrv.store.get("log") or {}
local tab

local function add(name, what)
  log[#log + 1] = { at = os.date("%m-%d %H:%M"), name = name, what = what }
  while #log > MAX do table.remove(log, 1) end
  mcsrv.store.set("log", log)
  tab:refresh()
end

mcsrv.on("player_join", function(e) add(e.name, "join") end)
mcsrv.on("player_leave", function(e) add(e.name, "leave") end)

tab = mcsrv.ui.tab({
  id = "log",
  title = "参加記録",
  hint = "j/k:移動 /:検索 c:消去",
  render = function()
    if #log == 0 then return { "まだ記録がありません" } end
    local rows = {}
    for i = #log, 1, -1 do
      local e = log[i]
      rows[#rows + 1] = {
        { e.at .. "  " },
        { e.what == "join" and "参加" or "退出", fg = e.what == "join" and "green" or "red" },
        { "  " .. e.name, bold = true },
      }
    end
    return rows
  end,
  on_key = function(key)
    if key == "c" then
      mcsrv.ui.confirm("参加記録をすべて消しますか?", function(yes)
        if yes then
          log = {}
          mcsrv.store.set("log", log)
          tab:refresh()
        end
      end)
    end
  end,
})
