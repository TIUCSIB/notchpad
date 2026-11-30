<script setup lang="ts">
import { ref, shallowRef, computed, watch, nextTick, onMounted, onBeforeUnmount } from 'vue'
import { EditorContent } from '@tiptap/vue-3'
import type { Editor } from '@tiptap/vue-3'
import TopToolbar from './components/TopToolbar.vue'
import BottomBar from './components/BottomBar.vue'
import LinkDialog from './components/LinkDialog.vue'
import QuickCapture from './components/QuickCapture.vue'
import Settings from './components/Settings.vue'
import SearchPanel from './components/SearchPanel.vue'
import SlashMenu from './components/SlashMenu.vue'
import SelectionMenu from './components/SelectionMenu.vue'
import { Motion } from 'motion-v'
import { useNotch } from './composables/useNotch'
import { usePillContent } from './composables/usePillContent'
import { usePillFeeds } from './composables/usePillFeeds'
import { useSettings, SETTINGS_DEFAULTS } from './composables/useSettings'
import { useApiErrors } from './composables/useApiErrors'
import { useSave } from './composables/useSave'
import { usePages } from './composables/usePages'
import { useEditorSetup, colorOptions, highlightColors } from './composables/useEditorSetup'
import { setImportLimitProvider } from './utils/dataConverter'
import { extractPageTitle, unnamedTitle } from './utils/pageTitle'
import { collectTodos } from './utils/todo'
import { closeSlashMenu } from './extensions/slashMenu'

const {
  appSettings,
  isLightTheme,
  appStyle,
  wallpaper,
  initSettingsListeners,
  cleanupSettings,
  loadSettings
} = useSettings()

// 后端命令失败(保存/读取/迁移)时 bridge 会写到这里;dbNotice 是启动时的库级提示
const { apiError, dismissApiError } = useApiErrors()
const dbNotice = ref('')

function dismissNotice() {
  // 一次只关掉当前显示的那条;若背后还有数据库提示,关掉错误后继续显示
  if (apiError.value) dismissApiError()
  else dbNotice.value = ''
}

// 导入备份的截断上限跟随设置里的页数上限
setImportLimitProvider(() => parseInt(appSettings.value.maxPages || '10', 10))

const linkPromptVisible = ref(false)
const linkUrlInput = ref('')
const settingsVisible = ref(false)
const searchVisible = ref(false)
const quickCaptureVisible = ref(false)
const quickCaptureSaving = ref(false)
// 呼出快速记录前是否是药丸态:保存/取消后据此决定要不要收回去
const quickCaptureWasNotched = ref(false)
const searchPanelEl = ref<InstanceType<typeof SearchPanel> | null>(null)
// Editor 内部结构复杂,deep ref 会对它做 UnwrapRef 展开,必须用 shallowRef(Tiptap 官方推荐)
const tempEditor = shallowRef<Editor | undefined>(undefined)
// 各页面共用同一个滚动容器(.content-body),按页面 id 记忆/恢复滚动位置
const contentBodyEl = ref<HTMLDivElement | null>(null)

const {
  saveStatus,
  flushSave,
  scheduleSave,
  cleanup: cleanupSave
} = useSave(
  tempEditor,
  // 用 getter 直接读真实状态,不再需要 pagesRef / currentIndexRef 两份镜像
  () => pages.value,
  () => currentIndex.value
)

const {
  pages,
  currentIndex,
  lastDeleted,
  loadPages,
  selectPage,
  addPage,
  deletePage,
  undoDelete,
  reorderPages,
  togglePinPage,
  getIsSwitching
} = usePages(
  tempEditor,
  flushSave,
  () => contentBodyEl.value,
  () => parseInt(appSettings.value.maxPages || '10', 10)
)

// 删除撤销 toast:出现后 5 秒自动消失;收起刘海时立即隐藏(见 isNotched watch)
const undoToastVisible = ref(false)
let undoToastTimer: ReturnType<typeof setTimeout> | null = null
watch(lastDeleted, (v) => {
  if (!v) {
    undoToastVisible.value = false
    return
  }
  undoToastVisible.value = true
  if (undoToastTimer) clearTimeout(undoToastTimer)
  undoToastTimer = setTimeout(() => {
    undoToastVisible.value = false
  }, 5000)
})

async function handleUndoDelete() {
  undoToastVisible.value = false
  await undoDelete()
}

async function handleQuickCaptureSave(text: string) {
  if (quickCaptureSaving.value) return
  quickCaptureSaving.value = true
  try {
    // 当前页防抖窗口内的编辑先落库,再追加到收集箱
    await flushSave()
    const result = await window.api.appendToInbox(text)
    // 收集箱可能刚被创建/内容已变:重载列表后选中它
    await loadPages()
    const idx = pages.value.findIndex((p) => p.id === result.page_id)
    if (idx >= 0) selectPage(idx)
    closeQuickCapture()
  } catch (e) {
    // 保留浮层让用户重试/复制;bridge 已把具体错误弹出来
    console.error('[Notchpad] quick capture failed:', e)
  } finally {
    quickCaptureSaving.value = false
  }
}

function closeQuickCapture() {
  quickCaptureVisible.value = false
  if (quickCaptureWasNotched.value) {
    quickCaptureWasNotched.value = false
    void window.api.enterNotch().catch(() => {})
  }
}

const {
  isNotched,
  isAnimating,
  pillHovered,
  panelAnimate,
  panelTransition,
  isLightTheme: notchIsLight,
  appReady,
  warmUpFirstExpand,
  updatePanelBg,
  cleanup: cleanupNotch
} = useNotch(pages, settingsVisible, linkPromptVisible, () => appStyle.value['--bg-main'])

// 药丸显示内容(时钟/一言/天气/自定义文字,按设置轮播);一言与天气由 feeds 调度拉取
const { quoteText: pillQuote, weatherText: pillWeather } = usePillFeeds(appSettings, isNotched)
// 待办来源:汇总所有页面里未勾选的任务;内容只在页面保存后变化,计算量可控
const pillTodo = computed(() => {
  const { total } = collectTodos(pages.value)
  return total > 0 ? `${total} 待办` : ''
})
const { displayText: pillText, currentSource: pillSource } = usePillContent(
  appSettings,
  pillQuote,
  pillWeather,
  pillTodo
)

watch(
  isLightTheme,
  (v) => {
    notchIsLight.value = v
  },
  { immediate: true }
)

// 切换风格包时同步展开态面板的背景色(motion-v 用内联色画面板)
watch(
  () => appStyle.value['--bg-main'],
  () => updatePanelBg()
)

// 弹层(设置/搜索/链接)打开期间暂停"离开窗口即收起":
// 原生下拉/菜单可能延伸出窗口边界,光标移到选项上会被误判为离开
watch([settingsVisible, searchVisible, linkPromptVisible, quickCaptureVisible], ([s, f, l, q]) => {
  window.api.setCollapsePause(Boolean(s || f || l || q))
})

// 收起刘海(窗口缩成药丸)时立即藏掉撤销 toast,避免它孤零零浮在 5 秒倒计时里;
// 斜杠菜单挂在 body 上,不随面板隐藏,也要一并收起
watch(isNotched, (notched) => {
  if (!notched) return
  closeSlashMenu()
  if (quickCaptureVisible.value) quickCaptureVisible.value = false
  if (undoToastVisible.value) {
    if (undoToastTimer) clearTimeout(undoToastTimer)
    undoToastVisible.value = false
  }
})

const {
  editor,
  editorRevision,
  formatBtns,
  setTextColor,
  setHighlight,
  clearTextColor,
  clearHighlightColor,
  currentTextColor,
  currentHighlightColor,
  confirmLink
} = useEditorSetup(scheduleSave, getIsSwitching, linkPromptVisible, linkUrlInput)
tempEditor.value = editor.value

// 当前页标题实时取自编辑器:一级标题刚敲下去就反映到标签上,不用等 600ms 落库
const liveTitle = ref<{ pageId: number | null; title: string }>({ pageId: null, title: '' })

function syncLiveTitle() {
  const page = pages.value[currentIndex.value]
  const ed = editor.value
  if (!page || !ed) return
  // 直接遍历文档树取 h1,避免每次输入都 getHTML() 序列化整篇内容
  let title = ''
  ed.state.doc.descendants((node) => {
    if (title) return false
    if (node.type.name === 'heading' && node.attrs.level === 1) {
      title = node.textContent.replace(/\s+/g, ' ').trim()
    }
    return true
  })
  liveTitle.value = { pageId: page.id, title }
}

watch(editor, (v, old) => {
  old?.off('update', syncLiveTitle)
  tempEditor.value = v
  if (v) {
    v.on('update', syncLiveTitle)
    nextTick(syncLiveTitle)
  }
})

// 切页时 setContent 未必触发 update(两页内容恰好相同),索引变化后再补一次
watch(currentIndex, () => nextTick(syncLiveTitle))

// 未变化的页面按内容缓存标题,避免每次输入都把十篇笔记重新解析一遍
const titleCache = new Map<string, string>()
function cachedTitle(html: string): string {
  const cached = titleCache.get(html)
  if (cached !== undefined) return cached
  const title = extractPageTitle(html)
  if (titleCache.size >= 200) titleCache.clear()
  titleCache.set(html, title)
  return title
}

const pageTitles = computed(() =>
  pages.value.map((page, i) => {
    if (i === currentIndex.value && liveTitle.value.pageId === page.id) {
      return liveTitle.value.title || unnamedTitle(i)
    }
    return cachedTitle(page.content || '') || unnamedTitle(i)
  })
)

const charCount = computed(() => {
  // 读取 revision 建立响应式依赖:editor.state 本身不是响应式对象
  void editorRevision.value
  return editor.value?.state.doc.textContent.length ?? 0
})

// 图片点击预览:点编辑器里的 img 弹出全屏遮罩
const previewSrc = ref('')
function handleEditorClick(e: MouseEvent) {
  const target = e.target as HTMLElement
  if (target.tagName === 'IMG' && previewSrc.value !== target.getAttribute('src')) {
    previewSrc.value = target.getAttribute('src') || ''
  }
}

// 药丸的命中尺寸直接把 useNotch 的目标尺寸(72/84 × 14/18)上报主进程。
// 不能用 ResizeObserver 实测 —— 面板收起动画的中间帧会被当成药丸尺寸上报,
// 把主进程的命中区域撑成几百像素宽,表现为"鼠标离开很远面板都收不回去"。
// 展开态尺寸无意义,不上报,主进程沿用上一次的药丸尺寸。
watch(
  [isNotched, pillHovered],
  () => {
    if (!isNotched.value) return
    const width = parseInt(panelAnimate.value.width)
    const height = parseInt(panelAnimate.value.height)
    if (width > 0 && height > 0) window.api.updatePillSize(width, height)
  },
  { immediate: true }
)

function handlePillClick() {
  if (appSettings.value.wakeMode === 'click') window.api.exitNotch()
}
function handleSettingsUpdate(s: Record<string, string>) {
  // _reload 是设置面板用来要求重载页面的信号;其余只保留应用认识的设置键,
  // 过滤掉 displayName / tauriUrlMigrated 这类后端内部键
  const { _reload, ...rest } = s
  appSettings.value = Object.fromEntries(
    Object.entries(SETTINGS_DEFAULTS).map(([k, d]) => [k, rest[k] ?? d])
  )
  if (_reload) loadPages()
}

function handleKeydown(e: KeyboardEvent) {
  // 快速记录浮层内的按键由组件自己处理,不再触发新建/删除页面等全局快捷键
  if (quickCaptureVisible.value) return
  const ctrl = e.ctrlKey || e.metaKey
  // 带 Alt 的组合留给系统与全局快捷键处理(例如 Ctrl+Alt+Z 呼出窗口),
  // 否则按下呼出键时还会顺带触发一次本地的撤销
  if (!ctrl || e.altKey) return
  const target = e.target as HTMLElement | null
  const inTextField =
    target?.tagName === 'INPUT' || target?.tagName === 'TEXTAREA' || !!target?.isContentEditable
  switch (e.key.toLowerCase()) {
    case 'n':
      e.preventDefault()
      addPage()
      break
    case 's':
      e.preventDefault()
      flushSave()
      break
    case 'z':
      // 编辑器聚焦时 Tiptap 自己的键位会执行 undo,这里再执行一步就退两格;
      // 焦点在输入框里则交给原生 undo,同时避免抢走焦点
      if (!e.shiftKey && !inTextField && !editor.value?.isFocused) {
        e.preventDefault()
        editor.value?.chain().focus().undo().run()
      }
      break
    case 'y':
      if (!inTextField && !editor.value?.isFocused) {
        e.preventDefault()
        editor.value?.chain().focus().redo().run()
      }
      break
    case 'f':
      e.preventDefault()
      searchVisible.value = true
      nextTick(() => searchPanelEl.value?.open())
      break
    case 'd':
      e.preventDefault()
      deletePage()
      break
    case 'w':
      e.preventDefault()
      window.api.closeWindow()
      break
    case 'm':
      if (e.shiftKey) {
        e.preventDefault()
        window.api.switchDisplay()
      }
      break
    case 'tab':
      e.preventDefault()
      if (pages.value.length > 0) {
        if (e.shiftKey) {
          selectPage((currentIndex.value - 1 + pages.value.length) % pages.value.length)
        } else {
          selectPage((currentIndex.value + 1) % pages.value.length)
        }
      }
      break
    case '1':
    case '2':
    case '3':
    case '4':
    case '5':
    case '6':
    case '7':
    case '8':
    case '9':
      e.preventDefault()
      // const pageNum = parseInt(e.key)
      if (parseInt(e.key) <= pages.value.length) selectPage(parseInt(e.key) - 1)
      break
  }
}

onMounted(async () => {
  await loadSettings()
  initSettingsListeners()
  await loadPages()
  appReady.value = true
  void window.api.purgeExpiredDeleted().catch(() => {})

  try {
    const notice = await window.api.getDbNotice()
    if (notice) dbNotice.value = notice
  } catch (e) {
    console.error('[Notchpad] getDbNotice failed:', e)
  }

  window.api.onNotchChange((v: boolean) => {
    isNotched.value = v
  })
  // 托盘退出:先把 600ms 防抖窗口内的编辑落库,再真正退出
  window.api.onQuitRequested(async () => {
    try {
      await flushSave()
    } catch (e) {
      console.error('[Notchpad] flush before quit failed:', e)
    }
    window.api.quitApp()
  })
  window.api.onQuickCapture((wasNotched) => {
    // 浮层已打开时重复按快捷键不重置输入内容
    if (quickCaptureVisible.value) return
    quickCaptureWasNotched.value = wasNotched
    quickCaptureSaving.value = false
    quickCaptureVisible.value = true
  })
  document.addEventListener('keydown', handleKeydown)
  window.addEventListener('blur', handleWindowBlur)

  // 趁窗口还是 opacity 0,把首次展开的冷启动开销静默预热掉;全部就绪后才亮窗
  await warmUpFirstExpand()
  window.api.rendererReady()
})

function handleWindowBlur() {
  // 切到别的应用时也落一次盘,降低系统关机/进程被杀时丢最后一笔的概率
  void flushSave()
}

onBeforeUnmount(() => {
  window.api.offNotchChange()
  window.api.offQuitRequested()
  window.api.offQuickCapture()
  editor.value?.destroy()
  cleanupSave()
  cleanupNotch()
  cleanupSettings()
  document.removeEventListener('keydown', handleKeydown)
  window.removeEventListener('blur', handleWindowBlur)
})
</script>

<template>
  <div class="app-root" :style="appStyle" :data-theme="appSettings.themeId || 'default'">
    <Motion
      :initial="{ opacity: 0, scale: 0.3 }"
      :class="[
        'panel-motion',
        {
          notched: isNotched,
          animating: isAnimating,
          'pill-hovered': pillHovered,
          'click-mode': appSettings.wakeMode === 'click'
        }
      ]"
      :animate="panelAnimate"
      :transition="panelTransition"
      :style="{
        pointerEvents: isNotched && appSettings.wakeMode !== 'click' ? 'none' : 'auto'
      }"
      @mouseenter="pillHovered = true"
      @mouseleave="pillHovered = false"
      @click="handlePillClick"
    >
      <div
        v-if="isNotched && pillText && !isAnimating && !pillHovered"
        :key="pillText"
        class="pill-content"
      >
        <!-- 一言长句持续横滚;时钟两行排版;其余短文字居中静止 -->
        <div v-if="pillSource === 'quote' && pillText.length > 12" class="pill-marquee">
          <span class="pill-marquee-track rolling">
            <span class="pill-marquee-seg">{{ pillText }}</span>
            <span class="pill-marquee-seg" aria-hidden="true">{{ pillText }}</span>
          </span>
        </div>
        <span v-else class="pill-static" :class="pillSource === 'clock' ? 'compact' : 'nowrap'">{{
          pillText
        }}</span>
      </div>
      <div class="panel" :class="{ 'has-wallpaper': wallpaper.enabled }">
        <!-- 壁纸层:负偏移给 blur 留余量,裁切由 .panel 的 overflow/clip-path 承担;
             收起态 .panel opacity 0,壁纸自然隐藏,药丸保持纯色 -->
        <template v-if="wallpaper.enabled">
          <div
            class="wallpaper-layer"
            :style="{ backgroundImage: `url('${wallpaper.url}')`, filter: wallpaper.blur }"
          />
          <div class="wallpaper-scrim" :style="{ background: wallpaper.scrim }" />
        </template>
        <TopToolbar
          :pages="pages"
          :titles="pageTitles"
          :current-index="currentIndex"
          :max-pages="parseInt(appSettings.maxPages || '10', 10)"
          :is-notched="isNotched"
          @select="selectPage"
          @add="addPage"
          @delete="deletePage"
          @reorder="reorderPages"
          @toggle-pin="togglePinPage"
        />

        <div v-show="currentIndex >= 0" class="editor-area">
          <div class="content-card">
            <div ref="contentBodyEl" class="content-body" @click="handleEditorClick">
              <EditorContent :editor="editor" />
            </div>
            <span class="char-count">{{ charCount }} 字</span>
            <BottomBar
              :format-btns="formatBtns"
              :editor-revision="editorRevision"
              @open-settings="settingsVisible = true"
            />
          </div>
          <div class="save-status">
            <div class="save-indicator" :class="{ saving: saveStatus === 'saving' }">
              <span class="save-dot saving" /> 保存中
            </div>
            <div class="save-indicator" :class="{ saved: saveStatus === 'saved' }">
              <span class="save-dot saved" /> 已保存
            </div>
            <div class="save-indicator" :class="{ failed: saveStatus === 'failed' }">
              <span class="save-dot failed" /> 保存失败
            </div>
          </div>
        </div>
        <div v-show="currentIndex < 0" class="editor-area empty">
          <p class="empty-hint">空白白的~</p>
        </div>
      </div>
    </Motion>
  </div>

  <Settings
    :visible="settingsVisible"
    :flush-save="flushSave"
    :current-page="pages[currentIndex] || null"
    @close="settingsVisible = false"
    @update-settings="handleSettingsUpdate"
  />
  <SlashMenu />
  <SelectionMenu
    :editor="editor"
    :is-notched="isNotched"
    :color-options="colorOptions"
    :highlight-colors="highlightColors"
    :current-text-color="currentTextColor"
    :current-highlight-color="currentHighlightColor"
    @set-text-color="setTextColor"
    @clear-text-color="clearTextColor"
    @clear-highlight-color="clearHighlightColor"
    @set-highlight="setHighlight"
  />
  <LinkDialog
    :visible="linkPromptVisible"
    :initial-url="linkUrlInput"
    @confirm="confirmLink"
    @cancel="linkPromptVisible = false"
  />
  <QuickCapture
    :visible="quickCaptureVisible"
    :saving="quickCaptureSaving"
    @save="handleQuickCaptureSave"
    @close="closeQuickCapture"
  />

  <SearchPanel
    v-if="searchVisible"
    ref="searchPanelEl"
    :pages="pages"
    @goto="selectPage"
    @close="searchVisible = false"
  />

  <Teleport to="body">
    <Transition name="img-preview">
      <div v-if="previewSrc" class="img-preview-overlay" @click="previewSrc = ''">
        <img :src="previewSrc" class="img-preview-img" alt="预览" />
      </div>
    </Transition>
  </Teleport>

  <Transition name="undo-toast">
    <div v-if="undoToastVisible && lastDeleted" class="undo-toast">
      <span class="undo-text">已删除「{{ lastDeleted.title }}」</span>
      <button class="undo-btn" @click="handleUndoDelete">撤销</button>
    </div>
  </Transition>
  <Transition name="undo-toast">
    <div v-if="apiError || dbNotice" class="undo-toast notice-toast" role="alert">
      <span class="undo-text">{{ apiError || dbNotice }}</span>
      <button class="undo-btn" @click="dismissNotice">知道了</button>
    </div>
  </Transition>
</template>

<style src="./App.css" />
