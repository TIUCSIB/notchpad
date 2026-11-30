<script setup lang="ts">
import { nextTick, ref, watch } from 'vue'

const props = defineProps<{ visible: boolean; saving?: boolean }>()
const emit = defineEmits<{
  (e: 'save', text: string): void
  (e: 'close'): void
}>()

const text = ref('')
const inputEl = ref<HTMLTextAreaElement | null>(null)

watch(
  () => props.visible,
  async (visible) => {
    if (!visible) return
    text.value = ''
    await nextTick()
    inputEl.value?.focus()
  }
)

function save() {
  if (props.saving) return
  const value = text.value.trim()
  if (!value) return
  emit('save', value)
}

function onKeydown(e: KeyboardEvent) {
  // 输入法组合中的 Enter/Esc 属于选字,不拦截
  if (e.isComposing) return
  if (e.key === 'Escape') {
    e.preventDefault()
    emit('close')
  } else if (e.key === 'Enter' && !e.shiftKey) {
    e.preventDefault()
    save()
  }
}
</script>

<template>
  <Teleport to="body">
    <Transition name="quick-capture">
      <div v-if="visible" class="qc-overlay" @click.self="emit('close')">
        <div class="qc-panel">
          <div class="qc-title">快速记录到「收集箱」</div>
          <textarea
            ref="inputEl"
            v-model="text"
            class="qc-input"
            rows="3"
            placeholder="记下一句话…"
            @keydown.stop="onKeydown"
          />
          <div class="qc-actions">
            <span class="qc-hint">Enter 保存 · Shift+Enter 换行 · Esc 取消</span>
            <button class="qc-btn" @click="emit('close')">取消</button>
            <button class="qc-btn primary" :disabled="saving || !text.trim()" @click="save">
              {{ saving ? '保存中…' : '保存' }}
            </button>
          </div>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>

<style scoped>
.qc-overlay {
  position: fixed;
  inset: 0;
  z-index: 9999;
  display: flex;
  align-items: flex-start;
  justify-content: center;
  padding-top: 52px;
  background: var(--overlay-bg, rgba(0, 0, 0, 0.4));
  border-radius: 0 0 20px 20px;
}

.qc-panel {
  width: min(420px, calc(100% - 32px));
  padding: 14px;
  border: 1px solid var(--border-strong, #3a3a3c);
  border-radius: 10px;
  background: var(--bg-card, #0f1014);
  box-shadow: 0 12px 32px rgba(0, 0, 0, 0.45);
}

.qc-title {
  margin-bottom: 10px;
  font-size: 12px;
  font-weight: 600;
  color: var(--text-secondary, #888);
}

.qc-input {
  box-sizing: border-box;
  width: 100%;
  min-height: 76px;
  max-height: 180px;
  padding: 9px 10px;
  resize: vertical;
  border: 1px solid var(--border-strong, #444);
  border-radius: 7px;
  outline: none;
  background: var(--input-bg, #1e1e1e);
  color: var(--text-primary, #e5e5e5);
  font-family: inherit;
  font-size: 13px;
  line-height: 1.6;
}

.qc-input:focus {
  border-color: var(--accent);
  box-shadow: 0 0 0 2px var(--accent-dim);
}

.qc-actions {
  display: flex;
  align-items: center;
  gap: 7px;
  margin-top: 10px;
}

.qc-hint {
  flex: 1;
  font-size: 10px;
  color: var(--label-color, #aaa);
  white-space: nowrap;
}

.qc-btn {
  padding: 5px 11px;
  border: 1px solid var(--border, #2a2a2c);
  border-radius: 6px;
  background: var(--bg-bar, #1a1a1a);
  color: var(--text-primary, #e5e5e5);
  font-size: 12px;
  cursor: pointer;
}

.qc-btn:hover {
  background: var(--hover-bg, #3a3a3a);
}

.qc-btn.primary {
  border-color: transparent;
  background: var(--accent);
  color: #fff;
}

.qc-btn.primary:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.quick-capture-enter-active,
.quick-capture-leave-active {
  transition: opacity 0.16s ease;
}

.quick-capture-enter-from,
.quick-capture-leave-to {
  opacity: 0;
}
</style>
