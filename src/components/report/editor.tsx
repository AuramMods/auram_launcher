import { useState } from 'react';
import { EditorContent, useEditor, useEditorState, type Editor } from '@tiptap/react';
import StarterKit from '@tiptap/starter-kit';
import { Markdown } from '@tiptap/markdown';
import { TaskItem, TaskList } from '@tiptap/extension-list';
import { TableKit } from '@tiptap/extension-table';
import { Bold, Italic, Strikethrough, Link, List, ListOrdered, ListChecks, Quote, Code, SquareCode, Minus, Undo, Redo, type LucideIcon } from 'lucide-react';
import { Button } from '@/components/ui/button';

const extensions = [
  StarterKit.configure({ underline: false, link: { openOnClick: false } }),
  TaskList, TaskItem.configure({ nested: true }), TableKit, Markdown,
];

type Tool = { name: string; icon: LucideIcon; active?: string; run: (editor: Editor) => void };
const tools: Tool[] = [
  { name: 'Bold', icon: Bold, active: 'bold', run: e => e.chain().focus().toggleBold().run() },
  { name: 'Italic', icon: Italic, active: 'italic', run: e => e.chain().focus().toggleItalic().run() },
  { name: 'Strikethrough', icon: Strikethrough, active: 'strike', run: e => e.chain().focus().toggleStrike().run() },
  { name: 'Bullet list', icon: List, active: 'bulletList', run: e => e.chain().focus().toggleBulletList().run() },
  { name: 'Numbered list', icon: ListOrdered, active: 'orderedList', run: e => e.chain().focus().toggleOrderedList().run() },
  { name: 'Task list', icon: ListChecks, active: 'taskList', run: e => e.chain().focus().toggleTaskList().run() },
  { name: 'Quote', icon: Quote, active: 'blockquote', run: e => e.chain().focus().toggleBlockquote().run() },
  { name: 'Inline code', icon: Code, active: 'code', run: e => e.chain().focus().toggleCode().run() },
  { name: 'Code block', icon: SquareCode, active: 'codeBlock', run: e => e.chain().focus().toggleCodeBlock().run() },
  { name: 'Horizontal rule', icon: Minus, run: e => e.chain().focus().setHorizontalRule().run() },
  { name: 'Undo', icon: Undo, run: e => e.chain().focus().undo().run() },
  { name: 'Redo', icon: Redo, run: e => e.chain().focus().redo().run() },
];
const levels = [1, 2, 3, 4, 5, 6] as const;

export function ReportEditor({ initial, onChange }: { initial: string; onChange: (markdown: string) => void }) {
  const [link, setLink] = useState<string | null>(null);
  const editor = useEditor({
    extensions, content: initial, contentType: 'markdown', injectCSS: false,
    editorProps: { attributes: { role: 'textbox', 'aria-labelledby': 'report-description', 'aria-multiline': 'true', spellcheck: 'true' } },
    onUpdate: ({ editor }) => onChange(editor.isEmpty ? '' : editor.getMarkdown()),
  });
  const state = useEditorState({ editor, selector: ({ editor: e }) => e && ({
    heading: levels.find(level => e.isActive('heading', { level })) ?? 0,
    active: tools.map(tool => !!tool.active && e.isActive(tool.active)), inTable: e.isActive('table'), link: e.isActive('link'),
  }) });
  if (!editor || !state) return null;
  function applyLink() {
    if (!editor || link === null) return;
    const chain = editor.chain().focus().extendMarkRange('link');
    if (!link.trim()) chain.unsetLink().run();
    else if (!chain.setLink({ href: link.trim() }).run()) return;
    setLink(null);
  }
  return <div className="report-editor">
    <div className="report-tools" role="group" aria-label="Description formatting">
      <select aria-label="Paragraph style" value={state.heading} onChange={event => {
        const level = levels.find(level => String(level) === event.target.value);
        if (level) editor.chain().focus().setHeading({ level }).run();
        else editor.chain().focus().setParagraph().run();
      }}><option value="0">Paragraph</option>{levels.map(level => <option key={level} value={level}>Heading {level}</option>)}</select>
      {tools.map(({ name, icon: Icon, active, run }, index) => <button type="button" key={name}
        aria-label={name} title={name} aria-pressed={active ? state.active[index] : undefined}
        onMouseDown={event => event.preventDefault()} onClick={() => run(editor)}><Icon size={15}/></button>)}
      <button type="button" aria-label="Edit link" title="Edit link" aria-pressed={state.link}
        onMouseDown={event => event.preventDefault()} onClick={() => setLink(editor.getAttributes('link').href ?? '')}><Link size={15}/></button>
      <select aria-label="Table actions" value="" onChange={event => {
        const chain = editor.chain().focus();
        switch (event.target.value) {
          case 'insert': chain.insertTable({ rows: 3, cols: 2, withHeaderRow: true }).run(); break;
          case 'row': chain.addRowAfter().run(); break;
          case 'column': chain.addColumnAfter().run(); break;
          case 'removeRow': chain.deleteRow().run(); break;
          case 'removeColumn': chain.deleteColumn().run(); break;
          case 'remove': chain.deleteTable().run(); break;
        }
      }}><option value="" disabled>Table</option><option value="insert" disabled={state.inTable}>Insert table</option>
        {state.inTable && <><option value="row">Add row</option><option value="column">Add column</option><option value="removeRow">Delete row</option><option value="removeColumn">Delete column</option><option value="remove">Delete table</option></>}
      </select>
    </div>
    {link !== null && <div className="report-link">
      <input aria-label="Link URL" autoFocus value={link} placeholder="https://…" onChange={event => setLink(event.target.value)}
        onKeyDown={event => { if (event.key === 'Enter') { event.preventDefault(); applyLink(); } if (event.key === 'Escape') { event.stopPropagation(); setLink(null); editor.commands.focus(); } }}/>
      <Button size="sm" onClick={applyLink}>{link.trim() ? 'Apply link' : 'Remove link'}</Button>
      <Button size="sm" variant="ghost" onClick={() => { setLink(null); editor.commands.focus(); }}>Cancel</Button>
    </div>}
    <EditorContent editor={editor}/>
  </div>;
}
