// Chat input keys: Enter sends, Ctrl/Cmd+Enter (or Shift+Enter) adds a new line.
import type React from 'react';

/** Puts a line break at the caret through the browser's edit stack, so React's onChange and undo both see it. */
function insertNewline(el: HTMLTextAreaElement) {
  if (!document.execCommand('insertText', false, '\n')) {
    el.setRangeText('\n', el.selectionStart, el.selectionEnd, 'end');
    el.dispatchEvent(new Event('input', { bubbles: true }));
  }
}

/**
 * What an Enter keypress in a chat textarea means: 'send', 'newline' (already handled), or null (not Enter / IME).
 * On 'send' the default is prevented; the caller sends.
 */
export function chatEnter(e: React.KeyboardEvent<HTMLTextAreaElement>): 'send' | 'newline' | null {
  if (e.key !== 'Enter' || e.nativeEvent.isComposing) return null;
  if (e.ctrlKey || e.metaKey) {
    e.preventDefault();
    insertNewline(e.currentTarget);
    return 'newline';
  }
  if (e.shiftKey) return 'newline';
  e.preventDefault();
  return 'send';
}
