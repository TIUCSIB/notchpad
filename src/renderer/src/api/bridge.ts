import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import type { Page } from '../../types'
import { reportApiError } from '../composables/useApiErrors'

/**
 * Tauri 版 window.api 兼容桥。
 *
 * 保持与 Electron preload 相同的调用签名,渲染层其余代码(App.vue / composables)零改动;
 * 每个方法对应 src-tauri 里一个 #[tauri::command]。在 main.ts 最早处 import 本模块即可。
 */

let notchUnlisten: (() => void) | null = null
let quitUnlisten: (() => void) | null = null
let quickCaptureUnlisten: (() => void) | null = null

/** 回收站条目(后端 list_deleted_pages 返回) */
export interface DeletedPageSummary {
  id: number
  title: string
  content: string
  deleted_at: string
}

/** 每日备份条目(后端 list_backups 返回) */
export interface BackupInfo {
  name: string
  bytes: number
}

/** 快速记录结果(后端 append_to_inbox 返回) */
export interface InboxAppendResult {
  pages: Page[]
  page_id: number
}

/**
 * invoke 的统一切面:后端命令现在返回 Result,失败会 reject。
 * 这里把错误翻译成中文提示并写入全局 toast,再把错误抛回调用方 ——
 * 调用方可以选择继续处理,但用户至少不会看到"静默失败"。
 */
function invokeSafe<T>(label: string, cmd: string, args?: Record<string, unknown>): Promise<T> {
  return invoke<T>(cmd, args).catch((error) => {
    const detail =
      typeof error === 'string' ? error : error instanceof Error ? error.message : String(error)
    console.error(`[Notchpad] ${label}失败:`, error)
    reportApiError(`${label}失败:${detail}`)
    throw error
  })
}

/** 不需要等待结果、也不希望产生 unhandled rejection 的后台调用 */
function invokeQuiet(label: string, cmd: string, args?: Record<string, unknown>): void {
  void invokeSafe<void>(label, cmd, args).catch(() => {})
}

/**
 * 后台数据源(一言/天气)专用:失败只写 console,不弹全局错误。
 * 网络波动是常态,原来的 fetch 失败也是静默回落,不该每秒打扰用户。
 */
function invokeBackground<T>(
  label: string,
  cmd: string,
  args?: Record<string, unknown>
): Promise<T> {
  return invoke<T>(cmd, args).catch((error) => {
    console.warn(`[Notchpad] ${label}失败:`, error)
    throw error
  })
}

const api = {
  getPages: (): Promise<Page[]> => invokeSafe('读取页面', 'get_pages'),
  addPage: (): Promise<Page[] | null> => invokeSafe('新建页面', 'add_page'),
  appendToInbox: (text: string): Promise<InboxAppendResult> =>
    invokeSafe('快速记录', 'append_to_inbox', { text }),
  deletePage: (id: number): Promise<boolean> => invokeSafe('删除页面', 'delete_page', { id }),
  restoreDeletedPage: (id: number): Promise<Page | null> =>
    invokeSafe('恢复页面', 'restore_deleted_page', { id }),
  listDeletedPages: (): Promise<DeletedPageSummary[]> =>
    invokeSafe('读取回收站', 'list_deleted_pages'),
  purgeExpiredDeleted: (): Promise<void> => invokeSafe('清理回收站', 'purge_expired_deleted'),
  updatePage: (id: number, content: string): Promise<Page | null> =>
    invokeSafe('保存页面', 'update_page', { id, content }),
  updatePageTitle: (id: number, title: string): Promise<Page | null> =>
    invokeSafe('保存标题', 'update_page_title', { id, title }),
  reorderPages: (ids: number[]): Promise<void> =>
    invokeSafe('调整页面顺序', 'reorder_pages', { ids }),
  togglePinPage: (id: number): Promise<Page[]> => invokeSafe('置顶页面', 'toggle_pin_page', { id }),
  enterNotch: (): Promise<void> => invokeSafe('收起面板', 'enter_notch'),
  setCollapsePause: (paused: boolean): void => {
    invokeQuiet('暂停自动收起', 'set_collapse_pause', { paused })
  },
  exitNotch: (): Promise<void> => invokeSafe('展开面板', 'exit_notch'),
  updatePillSize: (width: number, height: number): void => {
    invokeQuiet('更新药丸尺寸', 'update_pill_size', { width, height })
  },
  rendererReady: (): void => {
    invokeQuiet('渲染就绪', 'renderer_ready')
  },
  onNotchChange: (cb: (notched: boolean) => void): void => {
    void listen<boolean>('notch-changed', (e) => cb(e.payload))
      .then((un) => {
        notchUnlisten = un
      })
      .catch((error) => {
        console.error('[Notchpad] 监听刘海状态失败:', error)
        reportApiError('监听刘海状态失败')
      })
  },
  offNotchChange: (): void => {
    notchUnlisten?.()
    notchUnlisten = null
  },
  /** 托盘退出前先让渲染层 flush 自动保存;超时后主进程会兜底退出 */
  onQuitRequested: (cb: () => void): void => {
    void listen('quit-requested', () => cb())
      .then((un) => {
        quitUnlisten = un
      })
      .catch((error) => {
        console.error('[Notchpad] 监听退出请求失败:', error)
      })
  },
  offQuitRequested: (): void => {
    quitUnlisten?.()
    quitUnlisten = null
  },
  quitApp: (): void => {
    invokeQuiet('退出应用', 'quit_app')
  },
  /** 全局 Ctrl+Alt+N 快速记录;payload 是呼出前是否处于药丸态 */
  onQuickCapture: (cb: (wasNotched: boolean) => void): void => {
    void listen<boolean>('quick-capture', (e) => cb(e.payload))
      .then((un) => {
        quickCaptureUnlisten = un
      })
      .catch((error) => {
        console.error('[Notchpad] 监听快速记录失败:', error)
      })
  },
  offQuickCapture: (): void => {
    quickCaptureUnlisten?.()
    quickCaptureUnlisten = null
  },
  fetchQuote: (categories: string): Promise<string> =>
    invokeBackground('一言', 'fetch_quote', { categories }),
  fetchWeather: (apiKey: string, apiHost: string, city: string): Promise<string> =>
    invokeBackground('天气', 'fetch_weather', { apiKey, apiHost, city }),
  getSettings: (): Promise<Record<string, string>> => invokeSafe('读取设置', 'get_settings'),
  listFonts: (): Promise<string[]> => invokeSafe('枚举字体', 'list_fonts'),
  setSetting: (key: string, value: string): Promise<void> =>
    invokeSafe('保存设置', 'set_setting', { key, value }),
  resetSettings: (): Promise<void> => invokeSafe('重置设置', 'reset_settings'),
  getDbPath: (): Promise<string> => invokeSafe('读取数据库路径', 'get_db_path'),
  isDbFallback: (): Promise<boolean> => invokeSafe('检查数据库回落', 'is_db_fallback'),
  /** 启动时的数据库提示(自定义路径不可用/损坏库恢复),null = 一切正常 */
  getDbNotice: (): Promise<string | null> => invokeSafe('读取数据库提示', 'get_db_notice'),
  listBackups: (): Promise<BackupInfo[]> => invokeSafe('读取备份列表', 'list_backups'),
  restoreBackup: (name: string): Promise<void> =>
    invokeSafe('恢复备份', 'restore_backup', { name }),
  openBackupDir: (): Promise<void> => invokeSafe('打开备份目录', 'open_backup_dir'),
  chooseDbDir: (): Promise<string | null> => invokeSafe('选择目录', 'choose_db_dir'),
  relocateDb: (targetDir: string): Promise<{ ok: boolean; path?: string; error?: string }> =>
    invokeSafe('迁移数据库', 'relocate_db', { targetDir }),
  // url 由后端按平台拼好(Windows 走 http://notchpad.localhost,其余 notchpad://)
  saveAttachment: (
    dataUrl: string
  ): Promise<{ ok: boolean; name?: string; url?: string; error?: string }> =>
    invokeSafe('保存图片', 'save_attachment', { dataUrl }),
  readAttachment: (name: string): Promise<string | null> =>
    invokeSafe('读取图片', 'read_attachment', { name }),
  attachmentStats: (): Promise<{ ok: boolean; files?: number; bytes?: number; error?: string }> =>
    invokeSafe('统计附件', 'attachment_stats'),
  cleanAttachments: (): Promise<{
    ok: boolean
    deleted?: number
    freed?: number
    error?: string
  }> => invokeSafe('清理附件', 'clean_attachments'),
  switchDisplay: (): void => {
    invokeQuiet('切换显示器', 'switch_display')
  },
  closeWindow: (): void => {
    invokeQuiet('关闭窗口', 'close_window')
  },
  openExternal: (url: string): void => {
    invokeQuiet('打开链接', 'open_external', { url })
  }
}

export type Api = typeof api
;(window as unknown as { api: Api }).api = api

// window.api 的全局类型声明(原先在已删除的 Electron preload/index.d.ts 里)
declare global {
  interface Window {
    api: Api
  }
}
