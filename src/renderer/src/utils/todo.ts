/**
 * 药丸"待办"来源:从页面 HTML 里提取未勾选的任务。
 *
 * Tiptap TaskItem 的结构大致是:
 * <li data-type="taskItem" data-checked="false">
 *   <label>...</label>
 *   <div><p>任务文字</p></div>
 *   <ul>...嵌套子任务...</ul>
 * </li>
 * 只取 taskItem 自己的直接内容 div,避免父任务把嵌套子任务的文字也吞进来。
 */

export interface TodoSummary {
  total: number
  next: string
  /** next 所在页面的下标,-1 表示没有待办 */
  pageIndex: number
}

// 按整篇 HTML 缓存解析结果:保存时只有当前页内容变化,其余页面直接命中
const cache = new Map<string, string[]>()

export function uncheckedTasksInPage(html: string | null | undefined): string[] {
  if (!html) return []
  const cached = cache.get(html)
  if (cached) return cached

  const doc = new DOMParser().parseFromString(html, 'text/html')
  const tasks: string[] = []
  doc.querySelectorAll('li[data-type="taskItem"]').forEach((node) => {
    const li = node as HTMLElement
    if (li.getAttribute('data-checked') === 'true') return
    // Tiptap 把任务正文放在 li > div 里;嵌套任务在后面的 ul 里,不会混进来
    const content = Array.from(li.children).find((child) => child.tagName === 'DIV') ?? li
    const text = (content.textContent || '').replace(/\s+/g, ' ').trim()
    if (text) tasks.push(text)
  })

  if (cache.size >= 200) cache.clear()
  cache.set(html, tasks)
  return tasks
}

export function collectTodos(pages: Array<{ content?: string | null }>): TodoSummary {
  let total = 0
  let next = ''
  let pageIndex = -1

  pages.forEach((page, index) => {
    const tasks = uncheckedTasksInPage(page.content)
    if (!tasks.length) return
    total += tasks.length
    if (!next) {
      next = tasks[0]
      pageIndex = index
    }
  })

  return { total, next, pageIndex }
}
