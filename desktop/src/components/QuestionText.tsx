// S11（计划 §8.10/§8.11/G-16）：共享题面组件——题干、选项、提示、解析统一走
// KaTeX 渲染链（remark-math + rehype-katex），预处理沿用 src/markdown/prepare。
// 安全三件事照搬讲义页现成做法（§7.2/§7.4）：链接经 MarkdownLink 拦截；
// 不引入 rehype-raw（原始 HTML 不解析）；KaTeX trust/maxExpand 保持默认。
// 另把 img 映射成占位文字——外域图片虽被 CSP 挡住，但会留下破图标记。
import { memo } from 'react'
import ReactMarkdown from 'react-markdown'
import remarkGfm from 'remark-gfm'
import remarkMath from 'remark-math'
import rehypeKatex from 'rehype-katex'
import { MarkdownLink } from './UI'
import { prepareMarkdown } from '../markdown/prepare'
import rehypeKatexError from '../markdown/rehypeKatexError'

/** 图片不可信（模型生成内容 §7.4）：映射为占位文字，不产生任何加载请求 */
function PlaceholderImage({ alt }: { alt?: string }) {
  return <span className="form-help">（图片占位：{alt || '模型试图插入图片，已阻止'}）</span>
}

/** 题面/解析等短 Markdown 的统一渲染入口。memo 化与讲义页同口径：内容引用
 * 不变即跳过重解析。img 一律占位；链接交给 MarkdownLink（https 系统浏览器、
 * http 拦截说明、其余纯文本）。 */
export const QuestionText = memo(function QuestionText({ text }: { text: string }) {
  return (
    <ReactMarkdown
      remarkPlugins={[remarkGfm, remarkMath]}
      rehypePlugins={[rehypeKatex, rehypeKatexError]}
      components={{
        a: MarkdownLink,
        img: ({ alt }) => <PlaceholderImage alt={alt} />,
      }}
    >
      {prepareMarkdown(text)}
    </ReactMarkdown>
  )
})
