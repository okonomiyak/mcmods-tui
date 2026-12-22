-- コマンドとポップアップの例。
mcsrv.command("hello", function(args)
  local who = args ~= "" and args or "world"
  local info = mcsrv.server.info() or {}
  mcsrv.ui.popup({
    "Hello, " .. who .. "!",
    "",
    "サーバー: " .. tostring(info.type or "-") .. " " .. tostring(info.mc_version or ""),
    "MOD: " .. #mcsrv.server.mods() .. "  プラグイン: " .. #mcsrv.server.plugins(),
  }, { title = mcsrv.addon.name })
end, { desc = "挨拶とサーバー情報" })
