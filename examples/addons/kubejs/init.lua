-- KubeJS 対応アドオン。使い方は README.md を参照。

local TYPES = { "startup", "server", "client" }
local LOG_LIMIT = 2 * 1024 * 1024 -- ログは末尾からこれだけ読む
local HEAD_LIMIT = 8 * 1024 -- スクリプトの先頭コメントはこの範囲だけ読む
local RECENT = 30 -- 種類ごとに画面へ出すエラー・警告の数
local PARSE_SECONDS = 0.07 -- ログ 1 つの解析にかける時間の上限
local CHECK_AFTER = 3 -- 再読込のあと、ログを読むまでの秒数

local function T(ja, en)
  if mcsrv.lang() == "ja" then
    return ja
  end
  return en
end

local function notify(msg, is_error)
  mcsrv.notify(msg, is_error and "error" or nil)
end

local tab

-- ---------------------------------------------------------------- 環境

local function read_head(path, limit)
  local f = io.open(path, "rb")
  if not f then
    return nil
  end
  local s = f:read(limit) or ""
  f:close()
  return s
end

local function exists(path)
  local f = io.open(path, "rb")
  if f then
    f:close()
    return true
  end
  return false
end

local function kubejs_mod()
  local disabled
  for _, m in ipairs(mcsrv.server.mods()) do
    local file = m.file:lower()
    local is_kubejs = m.name:lower() == "kubejs"
      or file:match("^kubejs%-%d") ~= nil
      or file:match("^kubejs%-forge%-%d") ~= nil
      or file:match("^kubejs%-fabric%-%d") ~= nil
      or file:match("^kubejs%-neoforge%-%d") ~= nil
    if is_kubejs then
      if m.enabled then
        return m
      end
      disabled = m
    end
  end
  return disabled
end

local function version_of(mod)
  if mod.version:match("^%d") then
    return mod.version
  end
  return mod.file:match("(%d+%.%d+[%w%.%-%+]*)%.jar") or ""
end

-- KubeJS の版 (なければ Minecraft の版) から、書き方の世代を決める
local function detect(info, mod)
  local kube = mod and version_of(mod) or ""
  local major = tonumber(kube:match("^(%d+)"))
  local mc_major, mc_minor = (info.mc_version or ""):match("^(%d+)%.(%d+)")
  mc_major, mc_minor = tonumber(mc_major), tonumber(mc_minor)
  local legacy, hyphen
  if major and major >= 100 then
    legacy = major < 1900
    hyphen = major >= 2100
  elseif major then
    legacy = major < 6
    hyphen = major >= 7
  else
    legacy = mc_major == 1 and mc_minor <= 18
    hyphen = mc_major ~= nil and (mc_major > 1 or mc_minor >= 21)
  end
  return { version = kube, legacy = legacy, hyphen = hyphen }
end

local function env()
  local info = mcsrv.server.info()
  if not info then
    return nil
  end
  local mod = kubejs_mod()
  local e = detect(info, mod)
  e.info, e.mod = info, mod
  e.installed = mod ~= nil and mod.enabled
  e.root = info.dir .. "/kubejs"
  e.has_root = mcsrv.fs.list(e.root) ~= nil
  return e
end

local function scripts_dir(e, kind)
  return e.root .. "/" .. kind .. "_scripts"
end

-- ---------------------------------------------------------------- スクリプト

local head_cache = {}

local function parse_header(head, legacy)
  local h = { priority = 0, ignored = false, packmode = "", requires = {} }
  head = head:gsub("^\239\187\191", "")
  for raw in head:gmatch("[^\n]+") do
    local line = raw:match("^%s*(.-)%s*$")
    local body = line:match("^//%s*(.-)$")
    if body then
      local key, value
      if legacy then
        key, value = body:match("^([^:]-)%s*:%s*(.-)$")
        key = key and key:lower()
      else
        key, value = body:match("^([%w_]+)%s*[:=]?%s*(%-?[%w_]+)$")
      end
      if key == "priority" then
        h.priority = math.tointeger(tonumber(value)) or 0
      elseif key == "ignored" or key == "ignore" then
        h.ignored = value == "true"
      elseif key == "packmode" then
        h.packmode = value
      elseif key == "requires" then
        h.requires[#h.requires + 1] = value
      end
    elseif legacy and line ~= "" then
      -- 1.18.2 は先頭の連続したコメントだけを読む
      break
    end
  end
  return h
end

local function header(path, entry, legacy)
  local sig = entry.size .. ":" .. entry.mtime .. ":" .. tostring(legacy)
  local c = head_cache[path]
  if not c or c.sig ~= sig then
    c = { sig = sig, h = parse_header(read_head(path, HEAD_LIMIT) or "", legacy) }
    head_cache[path] = c
  end
  return c.h
end

local function is_script(name)
  if name:match("%.d%.ts$") then
    return false
  end
  return name:match("%.js$") ~= nil or name:match("%.ts$") ~= nil
end

-- 読み込まれる順 (priority が大きい順、次にパス) の一覧
local function scripts(e, kind)
  local dir = scripts_dir(e, kind)
  local entries, truncated = mcsrv.fs.list(dir, { recursive = true })
  local out = {}
  if not entries then
    return out, false
  end
  for _, f in ipairs(entries) do
    local base = f.path:match("^(.*)%.disabled$")
    local rel = base or f.path
    if not f.dir and is_script(rel) then
      local path = dir .. "/" .. f.path
      local h = header(path, f, e.legacy)
      out[#out + 1] = {
        kind = kind,
        rel = rel,
        path = path,
        disabled = base ~= nil,
        h = h,
        order = rel:lower(),
      }
    end
  end
  table.sort(out, function(a, b)
    if a.h.priority ~= b.h.priority then
      return a.h.priority > b.h.priority
    end
    if a.order ~= b.order then
      return a.order < b.order
    end
    return a.path < b.path
  end)
  return out, truncated
end

local function state_of(s)
  if s.disabled then
    return T("無効", "disabled"), "gray"
  end
  if s.h.ignored then
    return "ignored", "gray"
  end
  local cond = {}
  if s.h.packmode ~= "" and s.h.packmode ~= "default" then
    cond[#cond + 1] = "packmode:" .. s.h.packmode
  end
  for _, r in ipairs(s.h.requires) do
    cond[#cond + 1] = "requires:" .. r
  end
  if #cond > 0 then
    return table.concat(cond, " "), "yellow"
  end
  return T("有効", "enabled"), "green"
end

-- ---------------------------------------------------------------- ログ

-- logs/kubejs の中の、種類ごとのログファイル
local function log_files(e)
  local dir = e.info.dir .. "/logs/kubejs"
  local found = {}
  for _, f in ipairs(mcsrv.fs.list(dir) or {}) do
    found[f.name] = f
  end
  local exts = e.legacy and { ".txt", ".log" } or { ".log", ".txt" }
  local out = {}
  for _, kind in ipairs(TYPES) do
    for _, ext in ipairs(exts) do
      local f = found[kind .. ext]
      if f then
        out[kind] = {
          path = dir .. "/" .. f.name,
          sig = f.name .. ":" .. f.size .. ":" .. f.mtime,
        }
        break
      end
    end
  end
  return out
end

-- 末尾 limit バイト。大きいときは行の途中を捨てる
local function read_tail(path, limit)
  local f = io.open(path, "rb")
  if not f then
    return nil
  end
  local size = f:seek("end") or 0
  local cut = size > limit
  f:seek("set", cut and size - limit or 0)
  local s = f:read(limit) or ""
  f:close()
  if cut then
    s = s:match("\n(.*)$") or ""
  end
  return s, cut
end

local function source_of(msg)
  -- 行の先頭の "file.js#12: " (1.18.2 は "server_scripts:file.js:12: ")
  local head = msg:gsub("^%a+_scripts:", "")
  local file, line, rest = head:match("^([^#:'\"]-%.[jt]s)[#:](%d+): (.*)$")
  if not file then
    -- 文中の "(server_scripts:file.js#12)" など
    file, line = msg:match("%a+_scripts:([^#:%(%)]-%.[jt]s)[#:](%d+)")
    if not file then
      file = msg:match("%a+_scripts:([^#:%(%)]-%.[jt]s)")
    end
    rest = msg
  end
  return file, tonumber(line), rest
end

-- スタックトレースの続きの行か
local function is_trace(msg)
  return msg:match("^%s+at ") ~= nil
    or msg:match("^at ") ~= nil
    or msg:match("^Caused by:") ~= nil
    or msg:match("^Suppressed:") ~= nil
    or msg:match("^%.%.%. %d+") ~= nil
    or msg:match("^[%a_][%w_$]*%.[%a_][%w_$%.]*Exception") ~= nil
    or msg:match("^[%a_][%w_$]*%.[%a_][%w_$%.]*Error") ~= nil
end

-- "[HH:MM:SS]" より後ろを調べた結果
local function classify(tail)
  local level, msg
  if tail:sub(1, 5) == " [ERR" then
    level, msg = "error", tail:match("^ %[%u+%s*%] (.*)$")
  elseif tail:sub(1, 6) == " [WARN" then
    level, msg = "warn", tail:match("^ %[%u+%s*%] (.*)$")
  end
  if not msg then
    return { other = true }
  end
  msg = msg:gsub("^! ", "")
  local file, line, rest = source_of(msg)
  return { level = level, file = file, line = line, msg = rest, trace = is_trace(msg) }
end

local function parse_log(text)
  local r = { list = {}, errors = 0, warnings = 0, files = {} }
  local memo = {} -- 同じ行の繰り返し (tick ごとのエラーなど) は一度だけ調べる
  local last, lines = nil, 0
  local deadline = os.clock() + PARSE_SECONDS
  for line in text:gmatch("[^\r\n]+") do
    lines = lines + 1
    if lines % 1000 == 0 and os.clock() > deadline then
      r.partial = true
      break
    end
    if line:byte(1) == 91 then -- "["
      local tail = line:sub(11)
      local c = memo[tail]
      if not c then
        c = classify(tail)
        memo[tail] = c
      end
      if c.other then
        last = nil
      else
        local time = line:sub(2, 9)
        if last and c.trace and last.level == c.level and last.time == time then
          if not last.file and c.file then
            last.file, last.line = c.file, c.line
          end
        else
          last = { level = c.level, time = time, file = c.file, line = c.line, msg = c.msg }
          if c.level == "error" then
            r.errors = r.errors + 1
            if c.file then
              r.files[c.file] = (r.files[c.file] or 0) + 1
            end
          else
            r.warnings = r.warnings + 1
          end
          r.list[#r.list + 1] = last
          -- 表示に使う分だけ残す
          if #r.list >= RECENT * 4 then
            r.list = table.move(r.list, #r.list - RECENT + 1, #r.list, 1, {})
          end
        end
      end
    end
    -- "[" で始まらない行は、改行を含むメッセージの続き
  end
  if #r.list > RECENT then
    r.list = table.move(r.list, #r.list - RECENT + 1, #r.list, 1, {})
  end
  return r
end

local log_cache = {}

local function read_log(file)
  if not file then
    return { list = {}, errors = 0, warnings = 0, files = {}, missing = true }
  end
  local c = log_cache[file.path]
  if not c or c.sig ~= file.sig then
    local text, cut = read_tail(file.path, LOG_LIMIT)
    local r = parse_log(text or "")
    r.truncated = cut
    c = { sig = file.sig, r = r }
    log_cache[file.path] = c
  end
  return c.r
end

local function where(kind, x)
  local s = kind .. ": "
  if x.file then
    s = s .. x.file .. (x.line and (":" .. x.line) or "") .. "  "
  end
  return s .. x.msg
end

local function summary(errors, warnings)
  if errors == 0 and warnings == 0 then
    return "KubeJS: OK"
  end
  return T(
    "KubeJS: エラー " .. errors .. "件 / 警告 " .. warnings .. "件",
    "KubeJS: " .. errors .. " error(s) / " .. warnings .. " warning(s)"
  )
end

-- ---------------------------------------------------------------- 監視

local watched = {} -- kind -> { sig, errors, warnings }
local pending = nil -- 再読込の結果を待っている間
local last_env_key = ""

local function baseline()
  local e = env()
  if not e then
    return
  end
  local files = log_files(e)
  for _, kind in ipairs(TYPES) do
    local r = read_log(files[kind])
    watched[kind] = { sig = files[kind] and files[kind].sig, errors = r.errors, warnings = r.warnings }
  end
end

-- 変わったログだけ読み直す。件数が変わったら true
local function scan(e, kinds)
  local files = log_files(e)
  local changed, fresh = false, false
  for _, kind in ipairs(kinds) do
    local w = watched[kind] or { errors = 0, warnings = 0 }
    watched[kind] = w
    local sig = files[kind] and files[kind].sig
    if sig and sig ~= w.sig then
      local r = read_log(files[kind])
      fresh = true
      changed = changed or r.errors ~= w.errors or r.warnings ~= w.warnings
      w.sig, w.errors, w.warnings = sig, r.errors, r.warnings
    end
  end
  return changed, fresh
end

local function totals()
  local errors, warnings = 0, 0
  for _, w in pairs(watched) do
    errors = errors + w.errors
    warnings = warnings + w.warnings
  end
  return errors, warnings
end

mcsrv.on("ready", baseline)

mcsrv.on("server_start", function()
  -- 起動するとログは作り直されるので、次に変わったときは 0 件から数える
  for _, w in pairs(watched) do
    w.errors, w.warnings = 0, 0
  end
end)

mcsrv.every(3, function()
  local e = env()
  if not e then
    return
  end
  local key = tostring(e.installed) .. e.version .. tostring(e.info.running) .. tostring(e.has_root)
  if key ~= last_env_key then
    last_env_key = key
    tab:refresh()
  end
  if not e.info.running or pending then
    return
  end
  local changed = scan(e, TYPES)
  if changed then
    local errors, warnings = totals()
    notify(summary(errors, warnings), errors > 0)
    tab:refresh()
  end
end)

-- ---------------------------------------------------------------- 再読込

local function check_after(kinds, tries)
  mcsrv.after(CHECK_AFTER, function()
    local e = env()
    if not e then
      pending = nil
      return
    end
    local _, fresh = scan(e, kinds)
    if not fresh and tries > 1 then
      return check_after(kinds, tries - 1)
    end
    pending = nil
    local errors, warnings = 0, 0
    for _, kind in ipairs(kinds) do
      errors = errors + watched[kind].errors
      warnings = warnings + watched[kind].warnings
    end
    local msg = summary(errors, warnings)
    if not fresh then
      msg = msg .. T(" (ログは更新されていません)", " (the log did not change)")
    end
    notify(msg, errors > 0)
    tab:refresh()
  end)
end

local function reload_ready()
  local e = env()
  if not e then
    notify(T("サーバーのフォルダがありません", "no server folder"), true)
  elseif not e.installed then
    notify(T("KubeJS の MOD が見つかりません", "the KubeJS mod is not installed"), true)
  elseif not e.info.running then
    notify(T("サーバーが停止中なので再読込できません", "the server is stopped, so nothing can be reloaded"), true)
  else
    return e
  end
end

local function send_all(lines)
  for _, line in ipairs(lines) do
    local ok, err = mcsrv.send(line)
    if not ok then
      notify(T("コマンドを送れません: ", "cannot send the command: ") .. tostring(err or ""), true)
      return false
    end
  end
  return true
end

local function reload_scripts(what)
  if what == "client" then
    notify(T(
      "クライアントスクリプトはサーバーから再読込できません (クライアントで F3+T など)",
      "client scripts cannot be reloaded from the server"
    ), true)
    return
  end
  local kinds
  if what == "all" then
    kinds = { "startup", "server" }
  elseif what == "server" or what == "startup" then
    kinds = { what }
  else
    notify(":kjs reload [server|startup|all]", true)
    return
  end
  local e = reload_ready()
  if not e then
    return
  end
  local lines = {}
  local suffix = e.hyphen and "-scripts" or "_scripts"
  for _, kind in ipairs(kinds) do
    lines[#lines + 1] = "kubejs reload " .. kind .. suffix
  end
  scan(e, kinds)
  if not send_all(lines) then
    return
  end
  local msg = T("KubeJS を再読込しています…", "reloading KubeJS…")
  if what ~= "server" then
    msg = msg .. T(" (登録内容の反映にはサーバーの再起動が必要です)", " (registry changes need a server restart)")
  else
    msg = msg .. T(" (レシピ・タグの反映は R の /reload)", " (use R for /reload to apply recipes and tags)")
  end
  notify(msg)
  pending = true
  check_after(kinds, 2)
end

local function full_reload()
  if not reload_ready() then
    return
  end
  mcsrv.ui.confirm(T("/reload を実行しますか?", "Run /reload?"), function(yes)
    if not yes then
      return
    end
    local e = reload_ready()
    if not e then
      return
    end
    scan(e, { "server" })
    if send_all({ "reload" }) then
      notify(T("/reload を実行しました", "/reload sent"))
      pending = true
      check_after({ "server" }, 3)
    end
  end)
end

-- ---------------------------------------------------------------- ファイル操作

local function open_file(path, line)
  mcsrv.ui.edit(path, { line = line }, function(ok, err)
    if not ok then
      notify(tostring(err), true)
    end
    tab:refresh()
  end)
end

local function open_error(kind, x)
  local e = env()
  if not e then
    return
  end
  if not x.file or x.file:find("..", 1, true) then
    notify(T("このエラーはファイルを特定できません", "no file is named in this entry"), true)
    return
  end
  local path = scripts_dir(e, kind) .. "/" .. x.file
  if not exists(path) then
    path = path .. ".disabled"
  end
  if not exists(path) then
    notify(T("ファイルがありません: ", "file not found: ") .. x.file, true)
    return
  end
  open_file(path, x.line)
end

local function toggle(s)
  local from = s.path
  local to
  if s.disabled then
    to = from:gsub("%.disabled$", "")
  else
    to = from .. ".disabled"
  end
  if exists(to) then
    notify(T("同じ名前のファイルがあるので変更しません: ", "not renamed, the target exists: ")
      .. (to:match("[^/]+$") or to), true)
    return
  end
  local ok, err = os.rename(from, to)
  if not ok then
    notify(T("名前を変えられません: ", "cannot rename: ") .. tostring(err), true)
    return
  end
  local msg = s.disabled and T("有効にしました: ", "enabled: ") or T("無効にしました: ", "disabled: ")
  local note = ""
  if s.kind == "startup" then
    note = T(" (反映はサーバーの再起動後)", " (applies after a server restart)")
  elseif s.kind == "server" then
    note = T(" (反映は r で再読込)", " (press r to reload)")
  end
  notify(msg .. s.rel .. note)
  tab:refresh()
end

local TEMPLATES = {
  modern = {
    server = "ServerEvents.recipes(event => {\n  \n})\n",
    startup = "StartupEvents.registry('item', event => {\n  \n})\n",
    client = "ClientEvents.loggedIn(event => {\n  \n})\n",
  },
  legacy = {
    server = "onEvent('recipes', event => {\n  \n})\n",
    startup = "onEvent('item.registry', event => {\n  \n})\n",
    client = "onEvent('client.logged_in', event => {\n  \n})\n",
  },
}

local function bad_name(name)
  if name == "" or name:find('[%c\\:*?"<>|]') or name:sub(1, 1) == "/" or name:sub(-1) == "/" then
    return true
  end
  for part in (name .. "/"):gmatch("([^/]*)/") do
    if part == "" or part:match("^%.+$") then
      return true
    end
  end
  return false
end

local function new_script(kind, name)
  local e = env()
  if not e then
    notify(T("サーバーのフォルダがありません", "no server folder"), true)
    return
  end
  if not e.installed and not e.has_root then
    notify(T("KubeJS の MOD も kubejs/ フォルダもありません", "neither the KubeJS mod nor kubejs/ is here"), true)
    return
  end
  if not TEMPLATES.modern[kind or ""] or not name then
    notify(":kjs new <server|startup|client> <name>", true)
    return
  end
  name = name:match("^%s*(.-)%s*$")
  if bad_name(name) then
    notify(T("使えない名前です: ", "bad script name: ") .. name, true)
    return
  end
  if not is_script(name) then
    name = name .. ".js"
  end
  local path = scripts_dir(e, kind) .. "/" .. name
  if exists(path) or exists(path .. ".disabled") then
    notify(T("同じ名前のファイルがあります: ", "the file already exists: ") .. name, true)
    return
  end
  local ok, err = mcsrv.fs.mkdir(path:match("^(.*)/[^/]*$"))
  local f
  if ok then
    f, err = io.open(path, "wb")
  end
  if not f then
    notify(T("作れません: ", "cannot create: ") .. tostring(err), true)
    return
  end
  f:write("// priority: 0\n\n" .. TEMPLATES[e.legacy and "legacy" or "modern"][kind])
  f:close()
  notify(T("作りました: ", "created: ") .. kind .. "_scripts/" .. name)
  tab:refresh()
  open_file(path, 4)
end

-- ---------------------------------------------------------------- タブ

local meta = {} -- 行番号 -> { script = ... } / { entry = ..., kind = ... }

local function width_of(s)
  local n = 0
  for _, c in utf8.codes(s, true) do
    n = n + (c > 0x2e7f and 2 or 1)
  end
  return n
end

local function pad(s, w)
  return s .. string.rep(" ", math.max(0, w - width_of(s)))
end

local function render()
  meta = {}
  local rows = {}
  local function add(row, m)
    rows[#rows + 1] = row
    meta[#rows] = m
  end
  local function note(text, color)
    add({ { text = text, fg = color } })
  end

  local e = env()
  if not e then
    note(T("サーバーのフォルダがありません", "no server folder"), "yellow")
    return rows
  end
  add({
    { text = "KubeJS ", bold = true },
    { text = e.mod and e.version or T("未検出", "not found") },
    { text = "   Minecraft ", bold = true },
    { text = e.info.mc_version or "?" },
  })
  if not e.mod then
    note(T("KubeJS の MOD が見つかりません (mods/ を確認してください)", "the KubeJS mod was not found in mods/"), "yellow")
  elseif not e.mod.enabled then
    note(T("KubeJS の MOD が無効になっています", "the KubeJS mod is disabled"), "yellow")
  end
  if not e.info.running then
    note(T(
      "サーバー停止中: 編集と有効/無効の切り替えはできます。再読込はできません",
      "server stopped: you can edit and toggle scripts, but not reload"
    ), "gray")
  end
  if not e.has_root then
    note(T(
      "kubejs/ フォルダがありません (KubeJS を入れて一度サーバーを起動すると作られます)",
      "there is no kubejs/ folder (it is created when the server starts with KubeJS)"
    ), "yellow")
  end

  local files = log_files(e)
  local logs = {}
  local counts = {}
  for _, kind in ipairs(TYPES) do
    local r = read_log(files[kind])
    logs[kind] = r
    if not r.missing then
      local c = kind .. " " .. T("エラー ", "errors ") .. r.errors .. " / " .. T("警告 ", "warnings ") .. r.warnings
      counts[#counts + 1] = c
    end
  end
  if #counts > 0 then
    note(table.concat(counts, "   "))
  else
    note(T("KubeJS のログはまだありません", "no KubeJS logs yet"), "gray")
  end
  for _, kind in ipairs(TYPES) do
    if logs[kind].partial then
      note(kind .. T(
        ": 行が多すぎるので、時間内に読めた分だけを数えています",
        ": too many lines, only what was read in time is counted"
      ), "yellow")
    end
    if logs[kind].truncated then
      note(kind .. T(
        ": ログが大きいので末尾の 2 MiB だけを数えています",
        ": the log is large, only the last 2 MiB is counted"
      ), "yellow")
    end
  end

  for _, kind in ipairs(TYPES) do
    local list, truncated = scripts(e, kind)
    add("")
    add({ { text = kind .. "_scripts (" .. #list .. ")", fg = "cyan", bold = true } })
    if truncated then
      note(T("  ファイルが多いので一部だけ表示しています", "  too many files, the list is cut short"), "yellow")
    end
    for _, s in ipairs(list) do
      local label, color = state_of(s)
      local row = {
        { text = string.format("  %5d  ", s.h.priority) },
        { text = pad(label, 10) .. "  ", fg = color },
        { text = s.rel },
      }
      local n = logs[kind].files[s.rel]
      if n and not s.disabled then
        row[#row + 1] = { text = "  " .. T("エラー " .. n .. "件", n .. " error(s)"), fg = "red", bold = true }
      end
      add(row, { script = s })
    end
  end

  add("")
  add({ { text = T("最近のエラーと警告", "Recent errors and warnings"), fg = "cyan", bold = true } })
  local any = false
  for _, kind in ipairs(TYPES) do
    for _, x in ipairs(logs[kind].list) do
      any = true
      local err = x.level == "error"
      add({
        { text = err and "  ERROR " or "  WARN  ", fg = err and "red" or "yellow", bold = err },
        { text = where(kind, x) },
      }, { entry = x, kind = kind })
    end
  end
  if not any then
    note(T("  ありません", "  none"), "gray")
  end
  return rows
end

local function next_error(row)
  local n = 0
  for i in pairs(meta) do
    n = math.max(n, i)
  end
  for d = 1, n do
    local i = ((row or 0) + d - 1) % n + 1
    local m = meta[i]
    if m and m.entry and m.entry.level == "error" then
      tab:select(i)
      return
    end
  end
  notify(T("エラーはありません", "no errors"))
end

local function ask_new(default_kind)
  mcsrv.ui.input(
    T("新しいスクリプト ([server|startup|client] 名前)", "new script ([server|startup|client] name)"),
    function(text)
      if not text or text:match("^%s*$") then
        return
      end
      local kind, name = text:match("^%s*(%a+)%s+(.+)$")
      if not TEMPLATES.modern[kind or ""] then
        kind, name = default_kind, text
      end
      new_script(kind, name)
    end
  )
end

local function on_key(key, ctx)
  local m = ctx.row and meta[ctx.row] or {}
  if key == "<CR>" or key == "e" then
    if m.script then
      open_file(m.script.path)
    elseif m.entry then
      open_error(m.kind, m.entry)
    end
  elseif key == "x" then
    if m.script then
      toggle(m.script)
    end
  elseif key == "r" then
    reload_scripts("server")
  elseif key == "R" then
    full_reload()
  elseif key == "E" then
    next_error(ctx.row)
  elseif key == "a" then
    ask_new(m.script and m.script.kind or m.kind or "server")
  end
end

tab = mcsrv.ui.tab({
  id = "main",
  title = "KubeJS",
  hint = T(
    "Enter/e:編集  x:有効/無効  r:再読込  R:/reload  E:次のエラー  a:新規",
    "Enter/e:edit  x:toggle  r:reload  R:/reload  E:next error  a:new"
  ),
  render = render,
  on_key = on_key,
})

-- ---------------------------------------------------------------- コマンド

local function show_errors()
  local e = env()
  if not e then
    notify(T("サーバーのフォルダがありません", "no server folder"), true)
    return
  end
  local files = log_files(e)
  local lines = {}
  for _, kind in ipairs(TYPES) do
    for _, x in ipairs(read_log(files[kind]).list) do
      lines[#lines + 1] = (x.level == "error" and "ERROR " or "WARN  ") .. where(kind, x)
    end
  end
  if #lines == 0 then
    lines = { T("エラーと警告はありません", "no errors or warnings") }
  end
  mcsrv.ui.popup(lines, { title = T("KubeJS のエラー", "KubeJS errors") })
end

local function show_log(kind)
  kind = kind or "server"
  local e = env()
  if not e or not TEMPLATES.modern[kind] then
    notify(":kjs log [server|startup|client]", true)
    return
  end
  local file = log_files(e)[kind]
  local text = file and read_tail(file.path, 64 * 1024)
  if not text then
    notify(T("ログがありません: ", "no log: ") .. kind, true)
    return
  end
  local lines = {}
  for line in text:gmatch("[^\r\n]+") do
    lines[#lines + 1] = line
  end
  -- 新しい行が見えるように、末尾の 200 行を新しい順で出す
  local out = {}
  for i = #lines, math.max(1, #lines - 199), -1 do
    out[#out + 1] = lines[i]
  end
  mcsrv.ui.popup(out, { title = "KubeJS " .. kind .. " " .. T("(新しい順)", "(newest first)") })
end

mcsrv.command("kjs", function(args)
  local words = {}
  for w in args:gmatch("%S+") do
    words[#words + 1] = w
  end
  local sub = words[1]
  if not sub then
    mcsrv.tab("kubejs:main")
  elseif sub == "reload" then
    reload_scripts(words[2] or "server")
  elseif sub == "errors" then
    show_errors()
  elseif sub == "new" then
    new_script(words[2], args:match("^%s*new%s+%S+%s+(.+)$"))
  elseif sub == "log" then
    show_log(words[2])
  else
    notify(":kjs [reload [server|startup|all] | errors | new <type> <name> | log [type]]", true)
  end
end, { desc = T("KubeJS (reload / errors / new / log)", "KubeJS (reload / errors / new / log)") })
