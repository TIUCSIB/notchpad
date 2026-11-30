/**
 * Markdown 导入相关的纯逻辑。
 *
 * marked 会把 Markdown 里的原始 HTML 一并输出,Tiptap 的 schema 虽然会丢掉
 * 未知节点,但 href/src 里的 javascript: 和事件属性仍可能被保留,所以导入前
 * 再过一遍白名单式清理。
 */
import { marked } from 'marked'

export function escapeHtml(text: string): string {
  return text
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;')
}

/** 去掉段落首尾的纯文本空白(保留 <strong> 等行内标记) */
function trimTextEdges(el: Element) {
  while (el.firstChild?.nodeType === Node.TEXT_NODE) {
    const text = el.firstChild.textContent ?? ''
    const trimmed = text.replace(/^\s+/, '')
    if (trimmed) {
      el.firstChild.textContent = trimmed
      break
    }
    el.removeChild(el.firstChild)
  }
  while (el.lastChild?.nodeType === Node.TEXT_NODE) {
    const text = el.lastChild.textContent ?? ''
    const trimmed = text.replace(/\s+$/, '')
    if (trimmed) {
      el.lastChild.textContent = trimmed
      break
    }
    el.removeChild(el.lastChild)
  }
}

function directCheckbox(li: Element): HTMLInputElement | null {
  const input = Array.from(li.children).find(
    (child) => child.tagName === 'INPUT' && (child as HTMLInputElement).type === 'checkbox'
  )
  return (input as HTMLInputElement | undefined) ?? null
}

/**
 * marked 的 GFM 任务列表输出是 <ul><li><input type="checkbox"> 文本</li></ul>,
 * Tiptap 只认 ul[data-type=taskList] + li[data-type=taskItem],这里做一次结构转换,
 * 否则导入后任务会退化成普通列表。
 */
function convertTaskLists(doc: Document) {
  doc.querySelectorAll('ul').forEach((ul) => {
    const items = Array.from(ul.children).filter((el) => el.tagName === 'LI')
    if (!items.length) return
    const checkboxes = items.map((li) => directCheckbox(li))
    // 混合列表(部分带 checkbox)保持普通列表,避免 taskList 内容模型不合法
    if (checkboxes.some((checkbox) => !checkbox)) return

    ul.setAttribute('data-type', 'taskList')
    items.forEach((li, index) => {
      const checkbox = checkboxes[index]!
      li.setAttribute('data-type', 'taskItem')
      li.setAttribute('data-checked', checkbox.hasAttribute('checked') ? 'true' : 'false')
      checkbox.remove()

      // 把直接文本/行内节点收进 <p>,嵌套列表留在 li 里作为子块
      const inlineNodes = Array.from(li.childNodes).filter((node) => {
        if (node.nodeType === Node.ELEMENT_NODE) {
          const tag = (node as Element).tagName.toLowerCase()
          return tag !== 'ul' && tag !== 'ol' && tag !== 'p' && tag !== 'div'
        }
        return true
      })
      if (inlineNodes.length) {
        const paragraph = doc.createElement('p')
        inlineNodes.forEach((node) => paragraph.appendChild(node))
        if (paragraph.textContent?.trim() || paragraph.children.length) {
          trimTextEdges(paragraph)
          li.insertBefore(paragraph, li.firstChild)
        } else {
          paragraph.remove()
        }
      }
      if (!Array.from(li.children).some((child) => child.tagName === 'P')) {
        const paragraph = doc.createElement('p')
        li.insertBefore(paragraph, li.firstChild)
      }
    })
  })
}

/** 去掉脚本/内嵌框架、事件属性与 javascript: 链接,并转换 GFM 任务列表 */
export function sanitizeImportedHtml(html: string): string {
  const doc = new DOMParser().parseFromString(html, 'text/html')
  doc
    .querySelectorAll('script, style, iframe, object, embed, link, meta')
    .forEach((el) => el.remove())

  doc.querySelectorAll('*').forEach((node) => {
    const el = node as HTMLElement
    for (const attr of Array.from(el.attributes)) {
      const name = attr.name.toLowerCase()
      if (name.startsWith('on')) {
        el.removeAttribute(attr.name)
        continue
      }
      if ((name === 'href' || name === 'src') && /^\s*(javascript|vbscript):/i.test(attr.value)) {
        el.removeAttribute(attr.name)
      }
    }
  })

  convertTaskLists(doc)
  return doc.body.innerHTML
}

export function markdownToHtml(markdown: string): string {
  const html = marked.parse(markdown, { async: false, gfm: true, breaks: true })
  return sanitizeImportedHtml(String(html))
}

/** 没有 h1 时用文件名补一个,保证标签页有可读标题 */
export function ensurePageHeading(html: string, fallbackTitle: string): string {
  if (/<h1\b/i.test(html)) return html
  const title = fallbackTitle.trim() || '未命名'
  return `<h1>${escapeHtml(title)}</h1>${html}`
}
