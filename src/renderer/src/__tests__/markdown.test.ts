import { describe, expect, it } from 'vitest'
import { ensurePageHeading, markdownToHtml, sanitizeImportedHtml } from '../utils/markdown'

describe('markdownToHtml', () => {
  it('转换标题、加粗和列表', () => {
    const html = markdownToHtml('# 标题\n\n**加粗**\n\n- 一\n- 二')
    expect(html).toContain('<h1>标题</h1>')
    expect(html).toContain('<strong>加粗</strong>')
    expect(html).toContain('<li>一</li>')
  })
})

describe('sanitizeImportedHtml', () => {
  it('移除脚本、事件属性和 javascript: 链接', () => {
    const html = sanitizeImportedHtml(
      '<p onclick="evil()">a</p><script>alert(1)</script><a href="javascript:evil()">b</a>'
    )
    expect(html).not.toContain('<script')
    expect(html).not.toContain('onclick')
    expect(html).not.toContain('javascript:')
    expect(html).toContain('<p>a</p>')
  })

  it('把 GFM 任务列表转成 Tiptap taskList 结构', () => {
    const html = markdownToHtml('- [ ] 待办\n- [x] 已完成\n  - [ ] 子任务')
    expect(html).toContain('data-type="taskList"')
    expect(html).toContain('data-type="taskItem"')
    expect(html).toContain('data-checked="false"')
    expect(html).toContain('data-checked="true"')
    expect(html).toContain('<p>待办</p>')
    expect(html).toContain('<p>已完成</p>')
    expect(html).toContain('<p>子任务</p>')
  })
})

describe('ensurePageHeading', () => {
  it('没有 h1 时用文件名补标题', () => {
    expect(ensurePageHeading('<p>正文</p>', '我的笔记')).toBe('<h1>我的笔记</h1><p>正文</p>')
  })

  it('已有 h1 时不重复添加', () => {
    const html = '<h1>已有标题</h1><p>正文</p>'
    expect(ensurePageHeading(html, '文件名')).toBe(html)
  })

  it('文件名里的 HTML 会被转义', () => {
    expect(ensurePageHeading('', '<b>')).toBe('<h1>&lt;b&gt;</h1>')
  })
})
