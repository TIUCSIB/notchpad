<script setup lang="ts">
import { ref, watch, nextTick, onMounted, onBeforeUnmount } from 'vue'
import type { Editor } from '@tiptap/core'
import { Code2, Table } from 'lucide-vue-next'
import { Motion, AnimatePresence } from 'motion-v'
import { useFontPopups } from '../composables/useFontPopups'

/**
 * 选中正文时浮出的字体菜单:只保留字色(A)和底色(B),横向排布。
 */
const props = defineProps<{
  editor: Editor | undefined
  isNotched: boolean
  colorOptions: string[]
  highlightColors: string[]
  currentTextColor: () => string
  currentHighlightColor: () => string
}>()

const emit = defineEmits<{
  (e: 'setTextColor', color: string): void
  (e: 'clearTextColor'): void
  (e: 'setHighlight', color: string): void
  (e: 'clearHighlightColor'): void
}>()

const visible = ref(false)
// 光标在表格/代码块里时,即使没有选中文字也显示菜单(提供结构操作)
const tableMode = ref(false)
const codeMode = ref(false)
const menuStyle = ref<Record<string, string>>({})
// 色板/表格/语言弹层比菜单宽得多:靠边时改对齐方向,菜单本身始终贴着选区
const popupAlign = ref<'left' | 'center' | 'right'>('center')
// 表格/代码弹层较高,菜单贴近顶部时改为向下展开,避免被窗口上沿裁掉
const popupBelow = ref(false)
const { colorPopup, highlightPopup, tablePopup, codePopup, closeAll, toggle } = useFontPopups()

// 鼠标拖选过程中不弹菜单,松手后再显示,避免浮层挡住选区
let selecting = false

function hide() {
  visible.value = false
  closeAll()
}

function onEditorPointerDown() {
  selecting = true
  hide()
}

function onWindowPointerUp() {
  if (!selecting) return
  selecting = false
  nextTick(update)
}

function update() {
  if (selecting) return hide()
  const ed = props.editor
  if (!ed || ed.isDestroyed) return hide()
  const { from, to, empty } = ed.state.selection
  if (!ed.isFocused) return hide()
  const inTable = ed.isActive('table')
  const inCode = ed.isActive('codeBlock')
  // 代码块只在空块(刚插入)或选中代码时弹菜单,避免正常打字时一直跟着光标
  const emptyCodeBlock = inCode && ed.state.selection.$from.parent.textContent.length === 0
  // 离开对应结构时收起弹层,避免下次进入自动弹出
  if (!inTable) tablePopup.value = false
  if (!inCode) codePopup.value = false
  tableMode.value = inTable
  codeMode.value = inCode
  if (empty && !inTable && !emptyCodeBlock) return hide()

  const start = ed.view.coordsAtPos(from)
  const end = ed.view.coordsAtPos(to)
  // 优先用 DOM Range 的包围盒,它比单个 coordsAtPos 更贴近实际选中的文字
  const browserSelection = window.getSelection()
  const rawRect =
    browserSelection && browserSelection.rangeCount
      ? browserSelection.getRangeAt(0).getBoundingClientRect()
      : null
  const domRect = rawRect && (rawRect.width > 0 || rawRect.height > 0) ? rawRect : null

  const selLeft = domRect ? domRect.left : start.left
  const selRight = domRect ? domRect.right : end.right
  const selTop = domRect ? domRect.top : Math.min(start.top, end.top)
  const selBottom = domRect ? domRect.bottom : Math.max(start.bottom, end.bottom)

  // 菜单本身不只一个按钮(字色/底色/表格),按实际半宽留边,避免贴左/右被裁
  const x = Math.min(Math.max((selLeft + selRight) / 2, 52), window.innerWidth - 52)
  popupAlign.value = x < 170 ? 'left' : x > window.innerWidth - 170 ? 'right' : 'center'

  // 优先放在选区上方;上方放不下才翻到下方,并保证整块菜单不出窗口
  const menuH = 36
  const gap = 8
  const aboveTop = selTop - menuH - gap
  const belowTop = selBottom + gap
  const top = Math.min(
    Math.max(aboveTop >= 8 ? aboveTop : belowTop, 8),
    window.innerHeight - menuH - 8
  )

  // 表格语言弹层大约 190px 高:上方不够且下方更宽裕时向下展开
  const estimatedPopupHeight = 190
  const spaceAbove = top - 8
  const spaceBelow = window.innerHeight - top - menuH - 8
  popupBelow.value = spaceAbove < estimatedPopupHeight && spaceBelow > spaceAbove

  menuStyle.value = { left: `${x}px`, top: `${top}px` }
  visible.value = true
}

function toggleColor() {
  toggle(colorPopup)
}
function toggleHighlight() {
  toggle(highlightPopup)
}
function toggleTable() {
  toggle(tablePopup)
}
function toggleCode() {
  toggle(codePopup)
}

const codeLanguages: Array<{ value: string | null; label: string }> = [
  { value: null, label: '纯文本' },
  { value: 'javascript', label: 'JS' },
  { value: 'typescript', label: 'TS' },
  { value: 'json', label: 'JSON' },
  { value: 'xml', label: 'HTML' },
  { value: 'css', label: 'CSS' },
  { value: 'bash', label: 'Bash' },
  { value: 'python', label: 'Python' },
  { value: 'rust', label: 'Rust' },
  { value: 'sql', label: 'SQL' },
  { value: 'yaml', label: 'YAML' },
  { value: 'markdown', label: 'MD' }
]

function setCodeLanguage(language: string | null) {
  props.editor?.chain().focus().updateAttributes('codeBlock', { language }).run()
  closeAll()
}

function setAndClose(fn: () => void) {
  fn()
  closeAll()
}

type TableAction =
  | 'addRowBefore'
  | 'addRowAfter'
  | 'addColumnBefore'
  | 'addColumnAfter'
  | 'deleteRow'
  | 'deleteColumn'
  | 'mergeCells'
  | 'splitCell'
  | 'deleteTable'

function runTable(action: TableAction) {
  const ed = props.editor
  if (!ed) return
  const chain = ed.chain().focus()
  switch (action) {
    case 'addRowBefore':
      chain.addRowBefore().run()
      break
    case 'addRowAfter':
      chain.addRowAfter().run()
      break
    case 'addColumnBefore':
      chain.addColumnBefore().run()
      break
    case 'addColumnAfter':
      chain.addColumnAfter().run()
      break
    case 'deleteRow':
      chain.deleteRow().run()
      break
    case 'deleteColumn':
      chain.deleteColumn().run()
      break
    case 'mergeCells':
      chain.mergeCells().run()
      break
    case 'splitCell':
      chain.splitCell().run()
      break
    case 'deleteTable':
      chain.deleteTable().run()
      break
  }
  closeAll()
}

watch(
  () => props.editor,
  (ed, old) => {
    old?.off('selectionUpdate', update)
    old?.off('blur', hide)
    old?.view.dom.removeEventListener('pointerdown', onEditorPointerDown)
    if (ed) {
      ed.on('selectionUpdate', update)
      ed.on('blur', hide)
      ed.view.dom.addEventListener('pointerdown', onEditorPointerDown)
      nextTick(update)
    }
  },
  { immediate: true }
)

onMounted(() => {
  window.addEventListener('pointerup', onWindowPointerUp)
})

watch(
  () => props.isNotched,
  (v) => {
    if (v) hide()
  }
)

onBeforeUnmount(() => {
  window.removeEventListener('pointerup', onWindowPointerUp)
  props.editor?.off('selectionUpdate', update)
  props.editor?.off('blur', hide)
  props.editor?.view.dom.removeEventListener('pointerdown', onEditorPointerDown)
})
</script>

<template>
  <Teleport to="body">
    <Transition name="sel-menu">
      <div
        v-if="visible"
        class="selection-menu"
        :style="menuStyle"
        @pointerdown.prevent
        @click.stop
      >
        <div class="font-control-wrap">
          <button v-jelly class="fmt-btn" @click.stop="toggleColor">
            <span class="color-indicator" :style="{ borderBottomColor: currentTextColor() }"
              >A</span
            >
          </button>
          <div
            class="popup-anchor"
            :class="{
              below: popupBelow,
              left: popupAlign === 'left',
              right: popupAlign === 'right'
            }"
          >
            <div class="popup-centerer">
              <AnimatePresence>
                <Motion
                  v-if="colorPopup"
                  class="font-popup color-popup"
                  :initial="{ opacity: 0, y: 8, scale: 0.95 }"
                  :animate="{ opacity: 1, y: 0, scale: 1 }"
                  :exit="{ opacity: 0, y: 8, scale: 0.95 }"
                  :transition="{ type: 'spring', stiffness: 300, damping: 25, mass: 0.6 }"
                  @click.stop
                >
                  <button
                    class="color-swatch clear-swatch"
                    @click="setAndClose(() => emit('clearTextColor'))"
                  >
                    <span class="clear-diag"></span>
                  </button>
                  <button
                    v-for="c in colorOptions"
                    :key="c"
                    class="color-swatch"
                    :style="{ background: c }"
                    :class="{ active: currentTextColor() === c }"
                    @click="setAndClose(() => emit('setTextColor', c))"
                  />
                </Motion>
              </AnimatePresence>
            </div>
          </div>
        </div>

        <div class="font-control-wrap">
          <button v-jelly class="fmt-btn" @click.stop="toggleHighlight">
            <span class="highlight-label" :style="{ background: currentHighlightColor() }">B</span>
          </button>
          <div
            class="popup-anchor"
            :class="{
              below: popupBelow,
              left: popupAlign === 'left',
              right: popupAlign === 'right'
            }"
          >
            <div class="popup-centerer">
              <AnimatePresence>
                <Motion
                  v-if="highlightPopup"
                  class="font-popup color-popup"
                  :initial="{ opacity: 0, y: 8, scale: 0.95 }"
                  :animate="{ opacity: 1, y: 0, scale: 1 }"
                  :exit="{ opacity: 0, y: 8, scale: 0.95 }"
                  :transition="{ type: 'spring', stiffness: 300, damping: 25, mass: 0.6 }"
                  @click.stop
                >
                  <button
                    class="color-swatch clear-swatch"
                    @click="setAndClose(() => emit('clearHighlightColor'))"
                  >
                    <span class="clear-diag"></span>
                  </button>
                  <button
                    v-for="hc in highlightColors"
                    :key="hc"
                    class="color-swatch"
                    :style="{ background: hc }"
                    @click="setAndClose(() => emit('setHighlight', hc))"
                  />
                </Motion>
              </AnimatePresence>
            </div>
          </div>
        </div>

        <template v-if="tableMode">
          <div class="font-control-wrap">
            <button v-jelly class="fmt-btn" title="表格操作" @click.stop="toggleTable">
              <Table :size="14" :stroke-width="2.2" />
            </button>
            <div
              class="popup-anchor"
              :class="{
                below: popupBelow,
                left: popupAlign === 'left',
                right: popupAlign === 'right'
              }"
            >
              <div class="popup-centerer">
                <AnimatePresence>
                  <Motion
                    v-if="tablePopup"
                    class="font-popup table-popup"
                    :initial="{ opacity: 0, y: 8, scale: 0.95 }"
                    :animate="{ opacity: 1, y: 0, scale: 1 }"
                    :exit="{ opacity: 0, y: 8, scale: 0.95 }"
                    :transition="{ type: 'spring', stiffness: 300, damping: 25, mass: 0.6 }"
                    @click.stop
                  >
                    <button class="table-action" @click="runTable('addRowBefore')">上方加行</button>
                    <button class="table-action" @click="runTable('addRowAfter')">下方加行</button>
                    <button class="table-action" @click="runTable('addColumnBefore')">
                      左侧加列
                    </button>
                    <button class="table-action" @click="runTable('addColumnAfter')">
                      右侧加列
                    </button>
                    <button class="table-action" @click="runTable('deleteRow')">删除行</button>
                    <button class="table-action" @click="runTable('deleteColumn')">删除列</button>
                    <button class="table-action" @click="runTable('mergeCells')">合并单元格</button>
                    <button class="table-action" @click="runTable('splitCell')">拆分单元格</button>
                    <button class="table-action danger" @click="runTable('deleteTable')">
                      删除表格
                    </button>
                  </Motion>
                </AnimatePresence>
              </div>
            </div>
          </div>
        </template>

        <div v-if="codeMode" class="font-control-wrap">
          <button v-jelly class="fmt-btn" title="代码语言" @click.stop="toggleCode">
            <Code2 :size="14" :stroke-width="2.2" />
          </button>
          <div
            class="popup-anchor"
            :class="{
              below: popupBelow,
              left: popupAlign === 'left',
              right: popupAlign === 'right'
            }"
          >
            <div class="popup-centerer">
              <AnimatePresence>
                <Motion
                  v-if="codePopup"
                  class="font-popup table-popup code-popup"
                  :initial="{ opacity: 0, y: 8, scale: 0.95 }"
                  :animate="{ opacity: 1, y: 0, scale: 1 }"
                  :exit="{ opacity: 0, y: 8, scale: 0.95 }"
                  :transition="{ type: 'spring', stiffness: 300, damping: 25, mass: 0.6 }"
                  @click.stop
                >
                  <button
                    v-for="lang in codeLanguages"
                    :key="lang.label"
                    class="table-action"
                    @click="setCodeLanguage(lang.value)"
                  >
                    {{ lang.label }}
                  </button>
                </Motion>
              </AnimatePresence>
            </div>
          </div>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>

<style src="./SelectionMenu.css" />
