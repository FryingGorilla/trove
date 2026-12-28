// Model replies are untrusted: Markdown to HTML, then sanitised.
import DOMPurify from 'dompurify';
import hljs from 'highlight.js/lib/common';
import { Marked } from 'marked';

const escape = (text) => text.replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`);

const marked = new Marked({
  gfm: true,
  breaks: true,
  renderer: {
    code({ text, lang }) {
      const language = (lang || '').split(/\s/)[0];
      const known = hljs.getLanguage(language);
      const body = known ? hljs.highlight(text, { language }).value : escape(text);
      return `<figure class="code"><figcaption><span>${escape(language || 'text')}</span><button type="button" data-copy>Copy</button></figcaption><pre><code class="hljs">${body}</code></pre></figure>`;
    },
  },
});

DOMPurify.addHook('afterSanitizeAttributes', (node) => {
  if (node.tagName === 'A') {
    node.setAttribute('target', '_blank');
    node.setAttribute('rel', 'noopener noreferrer');
  }
});

export const render = (text) =>
  DOMPurify.sanitize(marked.parse(text), { FORBID_TAGS: ['img', 'style', 'form'], FORBID_ATTR: ['style'] });
