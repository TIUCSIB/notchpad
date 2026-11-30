import { ref } from 'vue'

/**
 * 全局 API 错误提示。
 *
 * bridge 在每次 invoke 失败时写入这里,App 底部常驻一条可关闭的提示。
 * 不做自动消失:数据类错误(保存失败/读取失败)必须让用户看见,
 * 而不是在 8 秒后被静默吞掉。
 */
export const apiError = ref('')

export function reportApiError(message: string) {
  apiError.value = message
}

export function dismissApiError() {
  apiError.value = ''
}

export function useApiErrors() {
  return { apiError, reportApiError, dismissApiError }
}
