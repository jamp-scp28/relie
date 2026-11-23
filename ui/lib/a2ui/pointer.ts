// RFC 6901 JSON Pointer helpers for A2UI data models.
// All writers are immutable: they return a new root and share untouched branches,
// so React can compare by reference.

import type { JsonValue } from './types';

export class PointerError extends Error {}

const escapeToken = (t: string) => t.replace(/~/g, '~0').replace(/\//g, '~1');
const unescapeToken = (t: string) => t.replace(/~1/g, '/').replace(/~0/g, '~');

/** "" and "/" both mean the whole document (A2UI uses "/" for the root). */
export function parsePointer(pointer: string): string[] {
  if (pointer === '' || pointer === '/') return [];
  if (!pointer.startsWith('/')) throw new PointerError(`JSON Pointer must start with "/": ${pointer}`);
  return pointer.slice(1).split('/').map(unescapeToken);
}

export function formatPointer(tokens: readonly (string | number)[]): string {
  return tokens.length === 0 ? '/' : '/' + tokens.map((t) => escapeToken(String(t))).join('/');
}

export function isAbsolutePointer(path: string): boolean {
  return path.startsWith('/');
}

/** Resolve an A2UI path against a scope: absolute paths pass through; relative ones
 *  ("name", "item/title") are appended to `scope` (the current template item). */
export function resolvePath(path: string, scope = '/'): string {
  if (isAbsolutePointer(path)) return path === '' ? '/' : path;
  if (path === '' || path === '.') return scope || '/';
  const base = parsePointer(scope || '/');
  return formatPointer([...base, ...path.split('/').map(unescapeToken)]);
}

/** Append a child token (string key or array index) to a pointer. */
export function joinPointer(pointer: string, token: string | number): string {
  return formatPointer([...parsePointer(pointer), token]);
}

const ARRAY_INDEX = /^(0|[1-9]\d*)$/;

function childOf(node: JsonValue | undefined, token: string): JsonValue | undefined {
  if (Array.isArray(node)) return ARRAY_INDEX.test(token) ? node[Number(token)] : undefined;
  if (node !== null && typeof node === 'object') {
    return Object.prototype.hasOwnProperty.call(node, token) ? (node as Record<string, JsonValue>)[token] : undefined;
  }
  return undefined;
}

/** Read the value at `pointer`, or undefined when any segment is missing. */
export function getPointer(doc: JsonValue | undefined, pointer: string): JsonValue | undefined {
  let node = doc;
  for (const token of parsePointer(pointer)) {
    node = childOf(node, token);
    if (node === undefined) return undefined;
  }
  return node;
}

export function hasPointer(doc: JsonValue | undefined, pointer: string): boolean {
  return getPointer(doc, pointer) !== undefined;
}

function setIn(node: JsonValue | undefined, tokens: string[], i: number, value: JsonValue): JsonValue {
  if (i === tokens.length) return value;
  const token = tokens[i];
  if (token === '__proto__' || token === 'constructor' || token === 'prototype') {
    throw new PointerError(`Refusing to write unsafe key: ${token}`);
  }
  if (Array.isArray(node)) {
    const idx = token === '-' ? node.length : ARRAY_INDEX.test(token) ? Number(token) : NaN;
    if (Number.isNaN(idx)) throw new PointerError(`Invalid array index "${token}"`);
    const next = node.slice();
    // Fill holes with null so the array stays valid JSON.
    while (next.length < idx) next.push(null);
    next[idx] = setIn(node[idx], tokens, i + 1, value);
    return next;
  }
  const obj: Record<string, JsonValue> = node !== null && typeof node === 'object' ? { ...node } : {};
  obj[token] = setIn(obj[token], tokens, i + 1, value);
  return obj;
}

/** Return a copy of `doc` with `value` written at `pointer`, creating missing
 *  intermediate objects. `-` appends to an array. Pointer "/" replaces the root. */
export function setPointer(doc: JsonValue | undefined, pointer: string, value: JsonValue): JsonValue {
  return setIn(doc, parsePointer(pointer), 0, value);
}

function removeIn(node: JsonValue | undefined, tokens: string[], i: number): JsonValue | undefined {
  if (node === undefined || node === null || typeof node !== 'object') return node;
  const token = tokens[i];
  const last = i === tokens.length - 1;
  if (Array.isArray(node)) {
    if (!ARRAY_INDEX.test(token)) return node;
    const idx = Number(token);
    if (idx >= node.length) return node;
    if (last) return [...node.slice(0, idx), ...node.slice(idx + 1)];
    const child = removeIn(node[idx], tokens, i + 1);
    if (child === node[idx]) return node;
    const next = node.slice();
    next[idx] = child as JsonValue;
    return next;
  }
  if (!Object.prototype.hasOwnProperty.call(node, token)) return node;
  if (last) {
    const { [token]: _removed, ...rest } = node;
    void _removed;
    return rest;
  }
  const child = removeIn(node[token], tokens, i + 1);
  if (child === node[token]) return node;
  return { ...node, [token]: child as JsonValue };
}

/** Return a copy of `doc` without the value at `pointer` (arrays are spliced).
 *  Removing "/" yields undefined. Missing paths return `doc` unchanged. */
export function removePointer(doc: JsonValue | undefined, pointer: string): JsonValue | undefined {
  const tokens = parsePointer(pointer);
  if (tokens.length === 0) return undefined;
  return removeIn(doc, tokens, 0);
}
