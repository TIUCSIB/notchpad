<script setup lang="ts">
import { computed } from 'vue'
import type { LucideIcon } from 'lucide-vue-next'
import { Settings } from 'lucide-vue-next'

interface FormatBtn {
  title: string
  icon: LucideIcon
  action: () => void
  isActive?: () => boolean
}

const props = defineProps<{
  formatBtns: FormatBtn[]
  /** 编辑器事务版本号:每次输入/选区变化都变,用来重算按钮 active 态 */
  editorRevision: number
}>()

const emit = defineEmits<{
  (e: 'openSettings'): void
}>()

const activeStates = computed(() => {
  void props.editorRevision
  return props.formatBtns.map((btn) => btn.isActive?.() ?? false)
})
</script>

<template>
  <div class="bottom-bar" @click.stop>
    <div class="format-group">
      <button
        v-for="(btn, i) in formatBtns"
        :key="btn.title"
        v-jelly
        class="fmt-btn"
        :class="{ active: activeStates[i] }"
        @click="btn.action"
      >
        <component :is="btn.icon" :size="14" :stroke-width="2.5" />
      </button>
    </div>
    <span class="bar-divider" aria-hidden="true"></span>
    <button v-jelly class="fmt-btn" title="设置" @click.stop="emit('openSettings')">
      <Settings :size="15" :stroke-width="2.2" />
    </button>
  </div>
</template>

<style src="./BottomBar.css" />
