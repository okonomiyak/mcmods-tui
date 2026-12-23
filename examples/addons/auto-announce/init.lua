-- タイマーと送信の例。
--   :announce-text <本文>     本文を変える
--   :announce-every <秒>      間隔を変える (60 秒以上)
local text = mcsrv.store.get("text") or "ルールを守って遊んでください"
local every = mcsrv.store.get("every") or 600
local timer

local function announce()
  local info = mcsrv.server.info()
  if info and info.running then
    mcsrv.send("say " .. text)
  end
end

local function start()
  if timer then timer:cancel() end
  timer = mcsrv.every(every, announce)
end

mcsrv.command("announce-text", function(args)
  if args ~= "" then
    text = args
    mcsrv.store.set("text", text)
  end
  mcsrv.notify("お知らせ: " .. text)
end, { desc = "お知らせの本文" })

mcsrv.command("announce-every", function(args)
  local n = tonumber(args)
  if n and n >= 60 then
    every = n
    mcsrv.store.set("every", every)
    start()
  end
  mcsrv.notify("お知らせの間隔: " .. every .. " 秒")
end, { desc = "お知らせの間隔 (秒)" })

start()
