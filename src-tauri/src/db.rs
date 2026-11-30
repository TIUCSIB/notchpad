//! 数据库层:rusqlite(内置 SQLite),与 Electron 版 db.ts 一一对应。
//!
//! better-sqlite3 与 rusqlite 写的是同一种标准 SQLite 文件,两边可互换使用同一份 memo.db。

use rusqlite::Connection;
use serde::Serialize;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::{Manager, State};

/// 全局应用状态:数据库连接 + 数据库路径 + 刘海状态机
pub struct App {
  pub db: Mutex<Option<Connection>>,
  pub db_path: Mutex<Option<PathBuf>>,
  pub notch: crate::notch::Notch,
  /// 自定义数据库路径不可达已回落到默认位置(启动时置位,前端查一次弹提示)
  pub db_fallback: std::sync::atomic::AtomicBool,
  /// 启动时的库级提示(自定义路径不可用/损坏库改用临时内存库),前端常驻显示
  pub db_notice: Mutex<Option<String>>,
  /// 当前连接是临时内存库:此时不能做文件级迁移/复制
  pub db_is_temp: std::sync::atomic::AtomicBool,
  /// 一言/天气的网络请求统一走后端,避免 WebView 的 CORS/CSP 限制
  pub http: reqwest::Client,
  /// 和风城市名 -> location id 缓存,减少 GeoAPI 调用
  pub weather_city_cache: Mutex<std::collections::HashMap<String, String>>,
}

#[derive(Serialize, Clone)]
pub struct Page {
  pub id: i64,
  pub title: String,
  pub content: String,
  pub sort_order: i64,
  pub pinned: i64,
  pub created_at: String,
  pub updated_at: String,
}

const PAGE_COLUMNS: &str = "id, title, content, sort_order, pinned, created_at, updated_at";
const PAGE_ORDER: &str = "pinned DESC, sort_order ASC, created_at ASC";

fn row_to_page(row: &rusqlite::Row) -> rusqlite::Result<Page> {
  Ok(Page {
    id: row.get("id")?,
    title: row.get("title")?,
    content: row.get("content")?,
    sort_order: row.get("sort_order")?,
    pinned: row.get("pinned")?,
    created_at: row.get("created_at")?,
    updated_at: row.get("updated_at")?,
  })
}

/// 与 Electron 版 userData 对齐(%APPDATA%/notchpad):老版本的数据(memo.db + attachments)
/// 新版直接沿用,零迁移。Tauri 按 identifier 派生的目录与它不同,这里显式指定。
pub fn app_data_dir(_app: &tauri::AppHandle) -> PathBuf {
  dirs::config_dir()
    .map(|d| d.join("notchpad"))
    .unwrap_or_else(|| std::env::temp_dir().join("notchpad"))
}

fn config_path(app: &tauri::AppHandle) -> PathBuf {
  app_data_dir(app).join("db-config.json")
}

/// 只读配置里的自定义路径(不校验存在性;init 判断回落时用)
fn read_custom_db_path_raw(app: &tauri::AppHandle) -> Option<PathBuf> {
  let text = fs::read_to_string(config_path(app)).ok()?;
  let value: serde_json::Value = serde_json::from_str(&text).ok()?;
  let path = value.get("dbPath")?.as_str()?;
  Some(PathBuf::from(path))
}

fn write_custom_db_path(app: &tauri::AppHandle, path: &Path) -> Result<(), String> {
  let text = serde_json::to_string_pretty(&json!({ "dbPath": path.to_string_lossy() }))
    .map_err(|e| e.to_string())?;
  fs::write(config_path(app), text).map_err(|e| format!("写入数据库路径配置失败: {e}"))
}

fn create_tables(conn: &Connection) -> rusqlite::Result<()> {
  conn.execute_batch(
    "CREATE TABLE IF NOT EXISTS pages (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      title TEXT NOT NULL DEFAULT '',
      content TEXT NOT NULL DEFAULT '',
      sort_order INTEGER DEFAULT 0,
      pinned INTEGER DEFAULT 0,
      created_at TEXT DEFAULT (datetime('now','localtime')),
      updated_at TEXT DEFAULT (datetime('now','localtime'))
    );
    CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
  )
}

/// 软删除暂存表:删除的页面先移进来,撤销窗口(约 24 小时)过后由渲染层
/// 通知真正清除。老库升级时按需建表
fn ensure_deleted_table(conn: &Connection) {
  let _ = conn.execute_batch(
    "CREATE TABLE IF NOT EXISTS deleted_pages (
      id INTEGER PRIMARY KEY,
      title TEXT NOT NULL DEFAULT '',
      content TEXT NOT NULL DEFAULT '',
      sort_order INTEGER DEFAULT 0,
      pinned INTEGER DEFAULT 0,
      created_at TEXT,
      updated_at TEXT,
      deleted_at TEXT DEFAULT (datetime('now','localtime'))
    );",
  );
}

/// 返回 (连接, 可选提示)。提示非空表示原库损坏、已备份并重建,
/// 前端需要让用户知道备份文件在哪里。
fn open_connection(path: &Path) -> Result<(Connection, Option<String>), String> {
  match Connection::open(path) {
    Ok(conn) => match conn.query_row("PRAGMA quick_check", [], |row| row.get::<_, String>(0)) {
      Ok(s) if s == "ok" => {
        create_tables(&conn).map_err(|e| format!("建表失败: {e}"))?;
        Ok((conn, None))
      }
      Ok(s) => {
        eprintln!("[Notchpad] 数据库 quick_check 未通过: {s}");
        // Windows 上必须先释放连接句柄,否则 rename 会报"文件正在使用"
        drop(conn);
        fresh_after_backup(path).map(|(conn, notice)| (conn, Some(notice)))
      }
      Err(e) => {
        eprintln!("[Notchpad] 数据库 quick_check 失败: {e}");
        drop(conn);
        fresh_after_backup(path).map(|(conn, notice)| (conn, Some(notice)))
      }
    },
    Err(e) => {
      eprintln!("[Notchpad] 打开数据库失败: {e}");
      fresh_after_backup(path).map(|(conn, notice)| (conn, Some(notice)))
    }
  }
}

/// 损坏恢复:原文件改名留档(唯一文件名,Windows 上不会因目标已存在而失败),
/// 再重建一个空库。任何一步失败都返回 Err,由 init 决定降级方案,绝不 panic。
fn fresh_after_backup(path: &Path) -> Result<(Connection, String), String> {
  let file_name = path
    .file_name()
    .and_then(|n| n.to_str())
    .unwrap_or("memo.db");
  let backup = path.with_file_name(format!("{file_name}.corrupt-{}.bak", chrono_like_stamp()));
  fs::rename(path, &backup)
    .map_err(|e| format!("损坏数据库无法改名备份({}): {e}", backup.display()))?;
  let conn = Connection::open(path).map_err(|e| format!("重建数据库失败: {e}"))?;
  create_tables(&conn).map_err(|e| format!("重建数据库表失败: {e}"))?;
  let notice = format!(
    "数据库文件损坏,原文件已备份为 {},已新建空库;请从备份恢复数据",
    backup.display()
  );
  Ok((conn, notice))
}

/// 启动时构建全局状态(在 setup 里 manage)
pub fn init(app: &tauri::AppHandle) -> App {
  let data_dir = app_data_dir(app);
  let _ = fs::create_dir_all(&data_dir);
  // 自定义路径不可达(移动硬盘/网络盘掉线)时回落默认位置——静默换库会让用户
  // 误以为数据丢失,把原因写进 db_notice 由前端常驻提示
  let custom = read_custom_db_path_raw(app);
  let db_fallback = custom.as_ref().is_some_and(|p| !p.exists());
  let mut notice = if db_fallback {
    Some("自定义数据库路径不可用,已临时使用默认位置;路径恢复后请重启应用".to_string())
  } else {
    None
  };
  let db_path = custom
    .filter(|p| p.exists())
    .unwrap_or_else(|| data_dir.join("memo.db"));
  let mut is_temp = false;
  let conn = match open_connection(&db_path) {
    Ok((conn, recovery_notice)) => {
      if let Some(message) = recovery_notice {
        notice = Some(message);
      }
      conn
    }
    Err(e) => {
      // 原文件已损坏且连改名都失败(被占用/权限)时,至少让应用能启动;
      // 用内存库并明确提示用户,避免启动即 panic 的崩溃循环
      let message = format!("数据库无法打开({e});本次运行使用临时内存库,请尽快备份原文件");
      eprintln!("[Notchpad] {message}");
      notice = Some(message);
      is_temp = true;
      let conn = Connection::open_in_memory().expect("无法创建临时内存数据库");
      let _ = create_tables(&conn);
      conn
    }
  };
  migrate_schema(&conn);
  let _ = conn.execute(
    "DELETE FROM deleted_pages WHERE deleted_at < datetime('now','localtime','-24 hours')",
    [],
  );
  // 每日备份在启动线程同步做:库刚打开、几乎无写入,VACUUM INTO 也足够安全
  daily_backup(&conn, &db_path);
  let http = reqwest::Client::builder()
    .timeout(std::time::Duration::from_secs(8))
    .build()
    .unwrap_or_else(|_| reqwest::Client::new());
  App {
    db: Mutex::new(Some(conn)),
    db_path: Mutex::new(Some(db_path)),
    notch: crate::notch::Notch::new(),
    db_fallback: std::sync::atomic::AtomicBool::new(db_fallback),
    db_notice: Mutex::new(notice),
    db_is_temp: std::sync::atomic::AtomicBool::new(is_temp),
    http,
    weather_city_cache: Mutex::new(std::collections::HashMap::new()),
  }
}

/// 启动/恢复备份后都要跑一遍的结构迁移
fn migrate_schema(conn: &Connection) {
  let _ = conn.execute("ALTER TABLE pages ADD COLUMN pinned INTEGER DEFAULT 0", []);
  migrate_attachment_urls(conn);
  ensure_deleted_table(conn);
}

/// 一次性迁移:Electron 时代的附件引用在 Windows 下走 http://notchpad.localhost,
/// 旧数据里的 notchpad:// 引用替换为新形式(非 Windows 平台仍用原始 scheme)
fn migrate_attachment_urls(conn: &Connection) {
  if !cfg!(windows) {
    return;
  }
  let migrated = get_setting(conn, "tauriUrlMigrated").is_none();
  if !migrated {
    return;
  }
  let _ = conn.execute(
    "UPDATE pages SET content = replace(content, 'notchpad://attachments/', 'http://notchpad.localhost/attachments/')",
    [],
  );
  let _ = set_setting_kv(conn, "tauriUrlMigrated", "true");
}

pub fn get_setting(conn: &Connection, key: &str) -> Option<String> {
  conn
    .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
      row.get(0)
    })
    .ok()
}

pub fn set_setting_kv(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
  conn
    .execute(
      "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
      [key, value],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

fn list_pages(conn: &Connection) -> Result<Vec<Page>, String> {
  let mut stmt = conn
    .prepare(&format!(
      "SELECT {PAGE_COLUMNS} FROM pages ORDER BY {PAGE_ORDER}"
    ))
    .map_err(|e| e.to_string())?;
  let rows = stmt.query_map([], row_to_page).map_err(|e| e.to_string())?;
  let mut pages = Vec::new();
  for row in rows {
    pages.push(row.map_err(|e| e.to_string())?);
  }
  Ok(pages)
}

/// 设置页里的页数上限(3~30),后端也按它兜底,防止绕过前端直接写入
fn max_pages(conn: &Connection) -> i64 {
  get_setting(conn, "maxPages")
    .and_then(|s| s.parse::<i64>().ok())
    .unwrap_or(10)
    .clamp(3, 30)
}

fn escape_html(text: &str) -> String {
  text
    .replace('&', "&amp;")
    .replace('<', "&lt;")
    .replace('>', "&gt;")
    .replace('"', "&quot;")
    .replace('\'', "&#39;")
}

/// 快速记录文本 -> Tiptap 段落 HTML;每行一个 <p>,空行忽略
fn quick_capture_html(text: &str) -> String {
  text
    .lines()
    .map(|line| line.trim())
    .filter(|line| !line.is_empty())
    .map(|line| format!("<p>{}</p>", escape_html(line)))
    .collect::<Vec<_>>()
    .join("")
}

/// 找"收集箱"页,没有就创建。页面 id 记在 settings.inboxPageId,
/// 页面被删后自动回退到按标题查找/重建。
fn find_or_create_inbox(conn: &Connection) -> Result<i64, String> {
  if let Some(id) = get_setting(conn, "inboxPageId").and_then(|s| s.parse::<i64>().ok()) {
    let exists: i64 = conn
      .query_row("SELECT COUNT(*) FROM pages WHERE id = ?1", [id], |r| {
        r.get(0)
      })
      .map_err(|e| e.to_string())?;
    if exists > 0 {
      return Ok(id);
    }
  }
  if let Ok(id) = conn.query_row(
    "SELECT id FROM pages WHERE title = '收集箱' ORDER BY id LIMIT 1",
    [],
    |r| r.get::<_, i64>(0),
  ) {
    let _ = set_setting_kv(conn, "inboxPageId", &id.to_string());
    return Ok(id);
  }

  let count: i64 = conn
    .query_row("SELECT COUNT(*) FROM pages", [], |r| r.get(0))
    .map_err(|e| e.to_string())?;
  let max = max_pages(conn);
  if count >= max {
    return Err(format!("页面已达上限({max} 页),无法创建收集箱"));
  }
  let max_order: i64 = conn
    .query_row("SELECT COALESCE(MAX(sort_order), -1) FROM pages", [], |r| {
      r.get(0)
    })
    .map_err(|e| e.to_string())?;
  conn
    .execute(
      "INSERT INTO pages (title, content, sort_order) VALUES ('收集箱', '<h1>收集箱</h1>', ?1)",
      [max_order + 1],
    )
    .map_err(|e| e.to_string())?;
  let id = conn.last_insert_rowid();
  set_setting_kv(conn, "inboxPageId", &id.to_string())?;
  Ok(id)
}

// ======== Tauri commands ========

/// 锁中毒不致命:持锁线程 panic 时数据本身仍一致,恢复使用而不是让
/// 后续所有命令跟着 panic
pub fn lock_db(state: &App) -> std::sync::MutexGuard<'_, Option<Connection>> {
  state.db.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn lock_db_path(state: &App) -> std::sync::MutexGuard<'_, Option<PathBuf>> {
  state.db_path.lock().unwrap_or_else(|p| p.into_inner())
}

fn with_conn<R>(
  state: &App,
  f: impl FnOnce(&Connection) -> Result<R, String>,
) -> Result<R, String> {
  let guard = lock_db(state);
  let conn = guard.as_ref().ok_or_else(|| "数据库未初始化".to_string())?;
  f(conn)
}

#[tauri::command(async)]
pub fn get_pages(state: State<'_, App>) -> Result<Vec<Page>, String> {
  with_conn(&state, list_pages)
}

#[tauri::command(async)]
pub fn add_page(state: State<'_, App>) -> Result<Vec<Page>, String> {
  with_conn(&state, |conn| {
    let count: i64 = conn
      .query_row("SELECT COUNT(*) FROM pages", [], |r| r.get(0))
      .map_err(|e| e.to_string())?;
    let max = max_pages(conn);
    if count >= max {
      return Err(format!("页面已达上限({max} 页)"));
    }
    let max_order: i64 = conn
      .query_row("SELECT COALESCE(MAX(sort_order), -1) FROM pages", [], |r| {
        r.get(0)
      })
      .map_err(|e| e.to_string())?;
    let changed = conn
      .execute(
        "INSERT INTO pages (title, content, sort_order) VALUES (?1, ?2, ?3)",
        rusqlite::params!["", "", max_order + 1],
      )
      .map_err(|e| e.to_string())?;
    if changed == 0 {
      return Err("新建页面失败:数据库未写入".into());
    }
    list_pages(conn)
  })
}

/// 全局快速记录:把文本追加到"收集箱"页,没有收集箱就按页数上限创建一个
#[tauri::command(async)]
pub fn append_to_inbox(state: State<'_, App>, text: String) -> Result<InboxAppendResult, String> {
  let html = quick_capture_html(&text);
  if html.is_empty() {
    return Err("内容为空".into());
  }
  with_conn(&state, |conn| {
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let id = find_or_create_inbox(&tx)?;
    let changed = tx
      .execute(
        "UPDATE pages SET content = content || ?1, updated_at = datetime('now','localtime')
         WHERE id = ?2",
        rusqlite::params![html, id],
      )
      .map_err(|e| e.to_string())?;
    if changed == 0 {
      return Err("收集箱页面不存在".into());
    }
    let pages = list_pages(&tx)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(InboxAppendResult { pages, page_id: id })
  })
}

#[tauri::command(async)]
pub fn delete_page(state: State<'_, App>, id: i64) -> Result<bool, String> {
  let guard = lock_db(&state);
  let Some(conn) = guard.as_ref() else {
    return Err("数据库未初始化".into());
  };
  ensure_deleted_table(conn);
  // 软删除:整行先移入 deleted_pages 撤销窗口内可恢复,再从 pages 删掉。
  // 用事务保证不会出现"已移入回收站但 pages 里还在"的中间态
  let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
  let moved = tx
    .execute(
      "INSERT OR REPLACE INTO deleted_pages
         (id, title, content, sort_order, pinned, created_at, updated_at)
       SELECT id, title, content, sort_order, pinned, created_at, updated_at
         FROM pages WHERE id = ?1",
      [id],
    )
    .map_err(|e| e.to_string())?;
  // 0 行表示页面不存在:不能当成功返回,否则前端会把本地页也删掉
  if moved == 0 {
    return Ok(false);
  }
  let deleted = tx
    .execute("DELETE FROM pages WHERE id = ?1", [id])
    .map_err(|e| e.to_string())?;
  tx.commit().map_err(|e| e.to_string())?;
  Ok(deleted > 0)
}

/// 撤销删除:把暂存的页面移回 pages。成功返回页面内容(渲染层用它重建视图)
/// 撤销窗口内暂存的已删页面(回收站列表用),按删除时间倒序
#[derive(Serialize, Clone)]
pub struct DeletedPage {
  pub id: i64,
  pub title: String,
  pub content: String,
  pub deleted_at: String,
}

/// 每日备份文件(设置页展示用)
#[derive(Serialize, Clone)]
pub struct BackupInfo {
  pub name: String,
  pub bytes: u64,
}

/// 快速记录结果:最新页面列表 + 收集箱页 id,前端据此重载并选中
#[derive(Serialize, Clone)]
pub struct InboxAppendResult {
  pub pages: Vec<Page>,
  pub page_id: i64,
}

#[tauri::command(async)]
pub fn list_deleted_pages(state: State<'_, App>) -> Result<Vec<DeletedPage>, String> {
  let guard = lock_db(&state);
  let Some(conn) = guard.as_ref() else {
    return Err("数据库未初始化".into());
  };
  ensure_deleted_table(conn);
  // UI 展示的是"最近 24 小时",查询也必须过滤,不能只靠启动时清理一次
  let mut stmt = conn
    .prepare(
      "SELECT id, title, content, deleted_at FROM deleted_pages
       WHERE deleted_at >= datetime('now','localtime','-24 hours')
       ORDER BY deleted_at DESC, id DESC",
    )
    .map_err(|e| e.to_string())?;
  let rows = stmt
    .query_map([], |row| {
      Ok(DeletedPage {
        id: row.get(0)?,
        title: row.get(1)?,
        content: row.get(2)?,
        deleted_at: row.get(3)?,
      })
    })
    .map_err(|e| e.to_string())?;
  let mut out = Vec::new();
  for row in rows {
    out.push(row.map_err(|e| e.to_string())?);
  }
  Ok(out)
}

#[tauri::command(async)]
pub fn restore_deleted_page(state: State<'_, App>, id: i64) -> Result<Option<Page>, String> {
  let guard = lock_db(&state);
  let Some(conn) = guard.as_ref() else {
    return Err("数据库未初始化".into());
  };
  ensure_deleted_table(conn);
  let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
  // 恢复也不能绕过页数上限:删除→新建→恢复会让页面数超过设置
  let exists: i64 = tx
    .query_row("SELECT COUNT(*) FROM pages WHERE id = ?1", [id], |r| {
      r.get(0)
    })
    .map_err(|e| e.to_string())?;
  if exists == 0 {
    let count: i64 = tx
      .query_row("SELECT COUNT(*) FROM pages", [], |r| r.get(0))
      .map_err(|e| e.to_string())?;
    let max = max_pages(&tx);
    if count >= max {
      return Err(format!("页面已达上限({max} 页),无法恢复"));
    }
  }
  let restored = tx
    .execute(
      "INSERT OR REPLACE INTO pages
         (id, title, content, sort_order, pinned, created_at, updated_at)
       SELECT id, title, content, sort_order, pinned, created_at, updated_at
         FROM deleted_pages WHERE id = ?1",
      [id],
    )
    .map_err(|e| e.to_string())?;
  if restored == 0 {
    return Ok(None);
  }
  tx.execute("DELETE FROM deleted_pages WHERE id = ?1", [id])
    .map_err(|e| e.to_string())?;
  let page = page_by_id(&tx, id)?;
  tx.commit().map_err(|e| e.to_string())?;
  Ok(page)
}

/// 清掉撤销窗口已过(超过 24 小时)的软删除暂存;启动时调用,
/// 回收站列表查询也会按 24 小时过滤,常驻场景不会显示过期条目
#[tauri::command(async)]
pub fn purge_expired_deleted(state: State<'_, App>) -> Result<(), String> {
  with_conn(&state, |conn| {
    ensure_deleted_table(conn);
    conn
      .execute(
        "DELETE FROM deleted_pages WHERE deleted_at < datetime('now','localtime','-24 hours')",
        [],
      )
      .map(|_| ())
      .map_err(|e| e.to_string())
  })
}

#[tauri::command(async)]
pub fn update_page(state: State<'_, App>, id: i64, content: String) -> Result<Page, String> {
  with_conn(&state, |conn| {
    let changed = conn
      .execute(
        "UPDATE pages SET content = ?1, updated_at = datetime('now','localtime') WHERE id = ?2",
        rusqlite::params![content, id],
      )
      .map_err(|e| e.to_string())?;
    if changed == 0 {
      return Err(format!("页面 {id} 不存在,保存失败"));
    }
    page_by_id(conn, id)?.ok_or_else(|| "保存后读取页面失败".to_string())
  })
}

#[tauri::command(async)]
pub fn update_page_title(state: State<'_, App>, id: i64, title: String) -> Result<Page, String> {
  with_conn(&state, |conn| {
    let changed = conn
      .execute(
        "UPDATE pages SET title = ?1, updated_at = datetime('now','localtime') WHERE id = ?2",
        rusqlite::params![title, id],
      )
      .map_err(|e| e.to_string())?;
    if changed == 0 {
      return Err(format!("页面 {id} 不存在,保存标题失败"));
    }
    page_by_id(conn, id)?.ok_or_else(|| "保存后读取页面失败".to_string())
  })
}

fn page_by_id(conn: &Connection, id: i64) -> Result<Option<Page>, String> {
  match conn.query_row(
    &format!("SELECT {PAGE_COLUMNS} FROM pages WHERE id = ?1"),
    [id],
    row_to_page,
  ) {
    Ok(page) => Ok(Some(page)),
    Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
    Err(e) => Err(e.to_string()),
  }
}

#[tauri::command(async)]
pub fn reorder_pages(state: State<'_, App>, ids: Vec<i64>) -> Result<(), String> {
  with_conn(&state, |conn| {
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    {
      let mut stmt = tx
        .prepare("UPDATE pages SET sort_order = ?1 WHERE id = ?2")
        .map_err(|e| e.to_string())?;
      for (index, id) in ids.iter().enumerate() {
        stmt
          .execute(rusqlite::params![index as i64, id])
          .map_err(|e| e.to_string())?;
      }
    }
    tx.commit().map_err(|e| e.to_string())
  })
}

#[tauri::command(async)]
pub fn toggle_pin_page(state: State<'_, App>, id: i64) -> Result<Vec<Page>, String> {
  with_conn(&state, |conn| {
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let pinned: i64 = tx
      .query_row("SELECT pinned FROM pages WHERE id = ?1", [id], |r| r.get(0))
      .map_err(|e| e.to_string())?;
    tx.execute(
      "UPDATE pages SET pinned = ?1 WHERE id = ?2",
      rusqlite::params![1 - pinned, id],
    )
    .map_err(|e| e.to_string())?;
    let ids: Vec<i64> = {
      let mut rows = tx
        .prepare(&format!("SELECT id FROM pages ORDER BY {PAGE_ORDER}"))
        .map_err(|e| e.to_string())?;
      let mapped = rows
        .query_map([], |r| r.get(0))
        .map_err(|e| e.to_string())?;
      let mut ids = Vec::new();
      for row in mapped {
        ids.push(row.map_err(|e| e.to_string())?);
      }
      ids
    };
    {
      let mut stmt = tx
        .prepare("UPDATE pages SET sort_order = ?1 WHERE id = ?2")
        .map_err(|e| e.to_string())?;
      for (index, id) in ids.iter().enumerate() {
        stmt
          .execute(rusqlite::params![index as i64, id])
          .map_err(|e| e.to_string())?;
      }
    }
    let pages = list_pages(&tx)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(pages)
  })
}

#[tauri::command(async)]
pub fn get_settings(
  state: State<'_, App>,
) -> Result<std::collections::BTreeMap<String, String>, String> {
  with_conn(&state, |conn| {
    let mut map = std::collections::BTreeMap::new();
    let mut stmt = conn
      .prepare("SELECT key, value FROM settings")
      .map_err(|e| e.to_string())?;
    let rows = stmt
      .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
      .map_err(|e| e.to_string())?;
    for row in rows {
      let (key, value) = row.map_err(|e| e.to_string())?;
      map.insert(key, value);
    }
    Ok(map)
  })
}

#[tauri::command(async)]
pub fn set_setting(
  app: tauri::AppHandle,
  state: State<'_, App>,
  key: String,
  value: String,
) -> Result<(), String> {
  // 先做系统级操作:失败时不要把设置写进库,避免界面显示"已开启"但系统没生效
  let mut auto_start_changed: Option<bool> = None;
  if key == "autoStart" {
    use tauri_plugin_autostart::ManagerExt as _;
    let launch = app.autolaunch();
    if value == "true" {
      launch
        .enable()
        .map_err(|e| format!("开启开机自启失败: {e}"))?;
    } else {
      launch
        .disable()
        .map_err(|e| format!("关闭开机自启失败: {e}"))?;
    }
    auto_start_changed = Some(value == "true");
  }
  if let Err(e) = with_conn(&state, |conn| set_setting_kv(conn, &key, &value)) {
    // 库写失败时把系统状态回滚,避免"系统已改、数据库没记住"的错位
    if let Some(enabled) = auto_start_changed {
      use tauri_plugin_autostart::ManagerExt as _;
      let launch = app.autolaunch();
      let _ = if enabled {
        launch.disable()
      } else {
        launch.enable()
      };
    }
    return Err(e);
  }
  if key == "wakeMode" {
    state.notch.set_wake_mode(&value);
    // 与 Electron 版一致:刘海状态下先设为穿透,click 模式由轮询在药丸上恢复
    let is_notched = state.notch.is_notched();
    if is_notched {
      if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_ignore_cursor_events(true);
      }
    }
  }
  Ok(())
}

#[tauri::command(async)]
pub fn reset_settings(app: tauri::AppHandle, state: State<'_, App>) -> Result<(), String> {
  with_conn(&state, |conn| {
    conn
      .execute("DELETE FROM settings", [])
      .map(|_| ())
      .map_err(|e| e.to_string())
  })?;
  // 设置表清空后,后端状态机也要回到默认值,否则界面显示"悬浮"、
  // 后端仍按上一次的"点击"执行,直到重启才恢复
  state.notch.set_wake_mode("hover");
  if state.notch.is_notched() {
    if let Some(window) = app.get_webview_window("main") {
      let _ = window.set_ignore_cursor_events(true);
    }
  }
  use tauri_plugin_autostart::ManagerExt as _;
  if let Err(e) = app.autolaunch().disable() {
    eprintln!("[Notchpad] 关闭开机自启失败: {e}");
  }
  Ok(())
}

#[tauri::command(async)]
pub fn get_db_path(state: State<'_, App>) -> String {
  lock_db_path(&state)
    .as_ref()
    .map(|p| p.to_string_lossy().into_owned())
    .unwrap_or_default()
}

/// 自定义数据库路径不可达已回落默认位置(前端启动时查一次,弹一次性提示)
#[tauri::command(async)]
pub fn is_db_fallback(state: State<'_, App>) -> bool {
  state.db_fallback.load(std::sync::atomic::Ordering::Relaxed)
}

/// 启动时的数据库提示(自定义路径不可用/损坏库改用内存库)。
/// 前端在窗口展开后常驻显示,避免 8 秒 toast 在药丸态被裁掉。
#[tauri::command(async)]
pub fn get_db_notice(state: State<'_, App>) -> Option<String> {
  state
    .db_notice
    .lock()
    .unwrap_or_else(|p| p.into_inner())
    .clone()
}

#[tauri::command(async)]
pub fn choose_db_dir(app: tauri::AppHandle) -> Option<String> {
  use tauri_plugin_dialog::DialogExt as _;
  app
    .dialog()
    .file()
    .blocking_pick_folder()
    .and_then(|file| file.as_path().map(|p| p.to_string_lossy().into_owned()))
}

#[tauri::command(async)]
pub fn relocate_db(
  app: tauri::AppHandle,
  state: State<'_, App>,
  target_dir: String,
) -> serde_json::Value {
  match relocate_inner(&app, &state, Path::new(&target_dir)) {
    Ok(path) => json!({ "ok": true, "path": path }),
    Err(e) => {
      eprintln!("[Notchpad] relocate-db error: {e}");
      json!({ "ok": false, "error": e.to_string() })
    }
  }
}

fn relocate_inner(
  app: &tauri::AppHandle,
  state: &App,
  target_dir: &Path,
) -> Result<String, String> {
  if state.db_is_temp.load(std::sync::atomic::Ordering::Relaxed) {
    return Err("当前使用临时内存库,无法迁移;请先修复原数据库文件".into());
  }
  let mut db_guard = lock_db(state);
  let mut path_guard = lock_db_path(state);
  if db_guard.as_ref().is_none() || path_guard.as_ref().is_none() {
    return Err("数据库未初始化".into());
  }
  let current = path_guard.clone().unwrap();
  let dest = target_dir.join("memo.db");

  if dest == current {
    write_custom_db_path(app, &dest)?;
    return Ok(dest.to_string_lossy().into_owned());
  }

  fs::create_dir_all(target_dir).map_err(|e| e.to_string())?;

  // 目标目录已有同名库时先改名备份,避免静默覆盖
  if dest.exists() {
    let stamp = chrono_like_stamp();
    let backup = dest.with_file_name(format!("memo.db.{stamp}.bak"));
    fs::rename(&dest, &backup).map_err(|e| e.to_string())?;
  }

  // db 锁持有期间没有并发写入,直接拷贝文件是一致的。
  // 全程不先关旧连接:任何一步失败,原连接原封不动,应用照常可用
  // (此前先 take() 关库,拷贝失败会让 db 留在 None,后续所有命令 panic)
  let old_attachments = current.parent().map(|p| p.join("attachments"));
  fs::copy(&current, &dest).map_err(|e| e.to_string())?;
  if let Some(old) = old_attachments {
    let new = target_dir.join("attachments");
    if old != new && old.exists() {
      copy_dir_recursive(&old, &new).map_err(|e| e.to_string())?;
    }
  }

  // open_connection 成功后才赋值,赋值会顺带 drop 旧连接
  let (conn, recovery_notice) =
    open_connection(&dest).map_err(|e| format!("打开目标数据库失败: {e}"))?;
  if let Some(message) = recovery_notice {
    eprintln!("[Notchpad] 迁移目标库损坏: {message}");
  }
  *db_guard = Some(conn);
  *path_guard = Some(dest.clone());
  // 配置写不进去时下次启动会回落到默认库,必须让用户知道,不能返回成功
  write_custom_db_path(app, &dest)?;
  Ok(dest.to_string_lossy().into_owned())
}

fn chrono_like_stamp() -> String {
  // 仅用于备份文件名唯一性,取纪元秒即可读且唯一
  std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .unwrap_or_default()
    .as_secs()
    .to_string()
}

fn backups_dir(db_path: &Path) -> PathBuf {
  db_path
    .parent()
    .unwrap_or_else(|| Path::new("."))
    .join("backups")
}

fn valid_backup_name(name: &str) -> bool {
  name.starts_with("memo.")
    && name.ends_with(".db")
    && !name.contains('/')
    && !name.contains('\\')
    && !name.contains("..")
}

/// 每日自动备份:在持有数据库锁时用 VACUUM INTO 生成一致性快照,保留最近 7 份。
/// 同一天只保留一份(文件名按日期),是误删/误清后的最后悔药。
///
/// 不用 fs::copy:常驻期间的备份可能撞上自动保存写入,拷出来的文件可能不一致;
/// VACUUM INTO 由 SQLite 自己生成一致的数据库副本。
pub fn daily_backup(conn: &Connection, db_path: &Path) {
  let backup_dir = backups_dir(db_path);
  if fs::create_dir_all(&backup_dir).is_err() {
    return;
  }
  let today = chrono_like_stamp_date();
  let target = backup_dir.join(format!("memo.{today}.db"));
  if target.exists() {
    return;
  }
  // 路径里的单引号要转义;Windows 反斜杠在 SQLite 字符串里可直接使用
  let target_sql = target.to_string_lossy().replace('\'', "''");
  if let Err(e) = conn.execute(&format!("VACUUM INTO '{target_sql}'"), []) {
    eprintln!("[Notchpad] 每日备份失败: {e}");
    return;
  }
  // 只保留最近 7 份
  let mut backups: Vec<PathBuf> = fs::read_dir(&backup_dir)
    .map(|entries| {
      entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
          p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("memo.") && n.ends_with(".db"))
        })
        .collect()
    })
    .unwrap_or_default();
  backups.sort();
  while backups.len() > 7 {
    let oldest = backups.remove(0);
    let _ = fs::remove_file(oldest);
  }
}

/// 常驻期间的备份入口:统一先拿数据库锁,避免与自动保存并发
pub fn daily_backup_now(state: &App) {
  let guard = lock_db(state);
  let Some(conn) = guard.as_ref() else { return };
  let Some(path) = lock_db_path(state).clone() else {
    return;
  };
  daily_backup(conn, &path);
}

#[tauri::command(async)]
pub fn list_backups(state: State<'_, App>) -> Result<Vec<BackupInfo>, String> {
  let Some(db_path) = lock_db_path(&state).clone() else {
    return Err("数据库未初始化".into());
  };
  let dir = backups_dir(&db_path);
  let Ok(entries) = fs::read_dir(&dir) else {
    return Ok(Vec::new());
  };
  let mut out = Vec::new();
  for entry in entries.flatten() {
    let Ok(name) = entry.file_name().into_string() else {
      continue;
    };
    if !valid_backup_name(&name) {
      continue;
    }
    let Ok(meta) = entry.metadata() else { continue };
    if meta.is_file() {
      out.push(BackupInfo {
        name,
        bytes: meta.len(),
      });
    }
  }
  // 文件名按 YYYYMMDD 排序,倒序即最新在前
  out.sort_by(|a, b| b.name.cmp(&a.name));
  Ok(out)
}

/// 恢复前先以只读方式校验备份,避免把损坏文件覆盖到当前库上
fn verify_backup_file(path: &Path) -> Result<(), String> {
  let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
    .map_err(|e| format!("备份文件无法打开: {e}"))?;
  let check: String = conn
    .query_row("PRAGMA quick_check", [], |row| row.get(0))
    .map_err(|e| format!("备份文件校验失败: {e}"))?;
  if check != "ok" {
    return Err(format!("备份文件校验失败: {check}"));
  }
  Ok(())
}

/// 用 backup_path 替换 db_path,成功时返回新连接。
/// 调用方必须确保当前数据库连接已释放(Windows 上否则无法改名/覆盖)。
/// 当前库会先改名成 memo.before-restore-<时间戳>.db 留档;失败时回滚。
fn replace_db_with_backup(db_path: &Path, backup_path: &Path) -> Result<Connection, String> {
  verify_backup_file(backup_path)?;

  let had_current = db_path.exists();
  let stamp = chrono_like_stamp();
  let mut safety = db_path.with_file_name(format!("memo.before-restore-{stamp}.db"));
  let mut suffix = 1;
  while safety.exists() {
    safety = db_path.with_file_name(format!("memo.before-restore-{stamp}-{suffix}.db"));
    suffix += 1;
  }
  if had_current {
    fs::rename(db_path, &safety).map_err(|e| format!("无法备份当前数据库: {e}"))?;
  }

  let rollback = |reason: String| -> Result<Connection, String> {
    let _ = fs::remove_file(db_path);
    if had_current {
      let _ = fs::rename(&safety, db_path);
    }
    Err(reason)
  };

  if let Err(e) = fs::copy(backup_path, db_path) {
    return rollback(format!("恢复备份失败: {e}"));
  }
  match open_connection(db_path) {
    Ok((conn, None)) => {
      // 备份可能来自旧版本,补齐 pinned 列/回收站表/附件 URL
      migrate_schema(&conn);
      Ok(conn)
    }
    Ok((conn, Some(message))) => {
      drop(conn);
      rollback(format!("恢复后数据库无法使用: {message}"))
    }
    Err(e) => rollback(format!("恢复后数据库无法使用: {e}")),
  }
}

/// 用 backups/ 里的某份备份替换当前数据库。
#[tauri::command(async)]
pub fn restore_backup(state: State<'_, App>, name: String) -> Result<(), String> {
  if !valid_backup_name(&name) {
    return Err("非法备份文件名".into());
  }
  let mut db_guard = lock_db(&state);
  let path_guard = lock_db_path(&state);
  let Some(db_path) = path_guard.clone() else {
    return Err("数据库未初始化".into());
  };
  let backup_path = backups_dir(&db_path).join(&name);
  if !backup_path.is_file() {
    return Err("备份文件不存在".into());
  }

  // Windows 上必须先释放当前连接,才能改名/覆盖库文件
  drop(db_guard.take());

  match replace_db_with_backup(&db_path, &backup_path) {
    Ok(conn) => {
      *db_guard = Some(conn);
      let was_temp = state
        .db_is_temp
        .swap(false, std::sync::atomic::Ordering::Relaxed);
      if was_temp {
        // 从临时内存库恢复到真实文件后,清掉"本次使用临时库"的提示
        *state.db_notice.lock().unwrap_or_else(|p| p.into_inner()) = None;
      }
      Ok(())
    }
    Err(e) => {
      // 恢复失败时把原库重新打开,保证后续命令仍可用
      if let Ok((conn, _)) = open_connection(&db_path) {
        *db_guard = Some(conn);
      }
      Err(e)
    }
  }
}

#[tauri::command(async)]
pub fn open_backup_dir(app: tauri::AppHandle, state: State<'_, App>) -> Result<(), String> {
  let Some(db_path) = lock_db_path(&state).clone() else {
    return Err("数据库未初始化".into());
  };
  let dir = backups_dir(&db_path);
  fs::create_dir_all(&dir).map_err(|e| format!("创建备份目录失败: {e}"))?;
  use tauri_plugin_opener::OpenerExt as _;
  app
    .opener()
    .open_path(dir.to_string_lossy().into_owned(), None::<&str>)
    .map_err(|e| e.to_string())
}

/// 本地日期 YYYYMMDD(备份文件名用,本地时区)
fn chrono_like_stamp_date() -> String {
  let secs = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .unwrap_or_default()
    .as_secs() as i64;
  // 东八区偏移按本地时间换算:直接用 libc localtime 的替代——手算偏移不可靠,
  // 改用 chrono 的最小实现:通过环境 TZ 不可行,这里用 UTC+8(产品主要面向中文用户)
  let local = secs + 8 * 3600;
  let days = local.div_euclid(86_400);
  // 自 1970-01-01 起的天数转 y/m/d(公历算法)
  let z = days + 719_468;
  let era = z.div_euclid(146_097);
  let doe = z.rem_euclid(146_097);
  let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
  let y = yoe + era * 400;
  let d = doe - (365 * yoe + yoe / 4 - yoe / 100);
  let mp = (5 * d + 2) / 153;
  let day = d - (153 * mp + 2) / 5 + 1;
  let month = if mp < 10 { mp + 3 } else { mp - 9 };
  let year = if month <= 2 { y + 1 } else { y };
  format!("{year:04}{month:02}{day:02}")
}

fn copy_dir_recursive(from: &Path, to: &Path) -> std::io::Result<()> {
  fs::create_dir_all(to)?;
  for entry in fs::read_dir(from)? {
    let entry = entry?;
    let ty = entry.file_type()?;
    let dest = to.join(entry.file_name());
    if ty.is_dir() {
      copy_dir_recursive(&entry.path(), &dest)?;
    } else {
      fs::copy(entry.path(), dest)?;
    }
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn corrupt_database_is_backed_up_and_recreated() {
    let dir = std::env::temp_dir().join(format!("notch-db-corrupt-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("memo.db");
    fs::write(&path, b"this is not a sqlite database").unwrap();

    let (conn, notice) = open_connection(&path).unwrap();

    assert!(notice.is_some(), "损坏库应返回提示");
    let count: i64 = conn
      .query_row("SELECT COUNT(*) FROM pages", [], |r| r.get(0))
      .unwrap();
    assert_eq!(count, 0, "应重建出空 pages 表");
    let has_backup = fs::read_dir(&dir)
      .unwrap()
      .flatten()
      .any(|entry| entry.file_name().to_string_lossy().contains(".corrupt-"));
    assert!(has_backup, "原损坏库应改名留档");
    drop(conn);
    let _ = fs::remove_dir_all(&dir);
  }

  fn make_marker_db(path: &Path, title: &str) {
    let conn = Connection::open(path).unwrap();
    create_tables(&conn).unwrap();
    conn
      .execute(
        "INSERT INTO pages (title, content) VALUES (?1, ?1)",
        [title],
      )
      .unwrap();
  }

  fn read_marker(path: &Path) -> String {
    let conn = Connection::open(path).unwrap();
    conn
      .query_row("SELECT title FROM pages LIMIT 1", [], |r| r.get(0))
      .unwrap()
  }

  #[test]
  fn restore_replaces_db_and_keeps_safety_copy() {
    let dir = std::env::temp_dir().join(format!("notch-db-restore-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("backups")).unwrap();
    let db_path = dir.join("memo.db");
    let backup_path = dir.join("backups").join("memo.20260101.db");
    make_marker_db(&db_path, "current");
    make_marker_db(&backup_path, "backup");

    let conn = replace_db_with_backup(&db_path, &backup_path).unwrap();
    let title: String = conn
      .query_row("SELECT title FROM pages LIMIT 1", [], |r| r.get(0))
      .unwrap();
    assert_eq!(title, "backup");
    drop(conn);

    let has_safety = fs::read_dir(&dir).unwrap().flatten().any(|entry| {
      entry
        .file_name()
        .to_string_lossy()
        .starts_with("memo.before-restore-")
    });
    assert!(has_safety, "恢复前当前库应留档");
    let _ = fs::remove_dir_all(&dir);
  }

  #[test]
  fn corrupt_backup_leaves_current_db_untouched() {
    let dir = std::env::temp_dir().join(format!("notch-db-restore-bad-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("backups")).unwrap();
    let db_path = dir.join("memo.db");
    let backup_path = dir.join("backups").join("memo.20260101.db");
    make_marker_db(&db_path, "current");
    fs::write(&backup_path, b"not a sqlite database").unwrap();

    let err = replace_db_with_backup(&db_path, &backup_path).unwrap_err();
    assert!(err.contains("备份文件"), "应报备份校验失败: {err}");
    assert_eq!(read_marker(&db_path), "current");
    let _ = fs::remove_dir_all(&dir);
  }

  #[test]
  fn quick_capture_escapes_html_and_splits_lines() {
    assert_eq!(quick_capture_html("a<b & c"), "<p>a&lt;b &amp; c</p>");
    assert_eq!(
      quick_capture_html("第一行\n第二行"),
      "<p>第一行</p><p>第二行</p>"
    );
    assert_eq!(quick_capture_html(" \n "), "");
  }

  #[test]
  fn find_or_create_inbox_is_idempotent() {
    let conn = Connection::open_in_memory().unwrap();
    create_tables(&conn).unwrap();

    let first = find_or_create_inbox(&conn).unwrap();
    let second = find_or_create_inbox(&conn).unwrap();
    assert_eq!(first, second, "重复调用应复用同一个收集箱");
    let title: String = conn
      .query_row("SELECT title FROM pages WHERE id = ?1", [first], |r| {
        r.get(0)
      })
      .unwrap();
    assert_eq!(title, "收集箱");
  }

  #[test]
  fn inbox_creation_respects_page_limit() {
    let conn = Connection::open_in_memory().unwrap();
    create_tables(&conn).unwrap();
    set_setting_kv(&conn, "maxPages", "3").unwrap();
    for _ in 0..3 {
      conn
        .execute(
          "INSERT INTO pages (title, content, sort_order) VALUES ('p', '', 0)",
          [],
        )
        .unwrap();
    }
    assert!(
      find_or_create_inbox(&conn).is_err(),
      "页数已满时不能偷偷多建一页"
    );
  }
}
