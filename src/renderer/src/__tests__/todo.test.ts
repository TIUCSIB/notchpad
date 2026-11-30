import { describe, expect, it } from 'vitest'
import { collectTodos, uncheckedTasksInPage } from '../utils/todo'

function task(text: string, checked = false, inner = ''): string {
  return `<li data-type="taskItem" data-checked="${checked}"><label><input type="checkbox"><span></span></label><div><p>${text}</p></div>${inner}</li>`
}

function list(items: string): string {
  return `<ul data-type="taskList">${items}</ul>`
}

describe('uncheckedTasksInPage', () => {
  it('只返回未勾选的任务', () => {
    const html = list(task('写周报') + task('已做完', true) + task('买菜'))
    expect(uncheckedTasksInPage(html)).toEqual(['写周报', '买菜'])
  })

  it('父任务不会把嵌套子任务的文字重复吞进来', () => {
    const html = list(task('父任务', false, list(task('子任务'))))
    expect(uncheckedTasksInPage(html)).toEqual(['父任务', '子任务'])
  })

  it('空内容/空任务不计数', () => {
    expect(uncheckedTasksInPage('')).toEqual([])
    expect(uncheckedTasksInPage(list(task('  ')))).toEqual([])
  })
})

describe('collectTodos', () => {
  it('汇总所有页面并记录下一条待办所在页', () => {
    const pages = [
      { content: '' },
      { content: list(task('第一件事') + task('第二件事')) },
      { content: list(task('第三件事')) }
    ]
    expect(collectTodos(pages)).toEqual({
      total: 3,
      next: '第一件事',
      pageIndex: 1
    })
  })

  it('没有待办时 total 为 0', () => {
    expect(collectTodos([{ content: list(task('已做完', true)) }])).toEqual({
      total: 0,
      next: '',
      pageIndex: -1
    })
  })
})
