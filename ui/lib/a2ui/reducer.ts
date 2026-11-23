// Pure A2UI v0.9 surface state: parse wire messages, fold them into per-surface
// state, resolve bindings, and build the action messages sent back to the agent.
// No React here — the renderer (A2UISurface) consumes these helpers.

import {
  A2UI_VERSION,
  ROOT_COMPONENT_ID,
  isChildTemplate,
  isDataBinding,
  isFunctionCall,
  type ActionMessage,
  type AnyComponent,
  type ChildList,
  type DynamicValue,
  type EventAction,
  type JsonObject,
  type JsonValue,
  type ServerMessage,
  type ServerMessageKind,
  type Theme,
} from './types';
import { getPointer, joinPointer, removePointer, resolvePath, setPointer } from './pointer';

export interface SurfaceState {
  surfaceId: string;
  catalogId: string;
  theme?: Theme;
  sendDataModel: boolean;
  /** Flat adjacency list, keyed by component id. */
  components: Record<string, AnyComponent>;
  dataModel: JsonValue;
  /** Bumped on every change so consumers can memoize cheaply. */
  revision: number;
}

export type SurfacesState = Record<string, SurfaceState>;

export const EMPTY_SURFACES: SurfacesState = Object.freeze({}) as SurfacesState;

// ── Parsing ──────────────────────────────────────────────────────────────────

export type ParseResult = { ok: true; message: ServerMessage } | { ok: false; error: string };

const KINDS: ServerMessageKind[] = ['createSurface', 'updateComponents', 'updateDataModel', 'deleteSurface'];
const isObj = (v: unknown): v is Record<string, unknown> => typeof v === 'object' && v !== null && !Array.isArray(v);

export function messageKind(msg: ServerMessage): ServerMessageKind {
  return KINDS.find((k) => k in msg)!;
}

/** Validate an untrusted value (already JSON-parsed, or a raw JSON string) as a v0.9 server message. */
export function parseServerMessage(input: unknown): ParseResult {
  let raw = input;
  if (typeof raw === 'string') {
    try {
      raw = JSON.parse(raw);
    } catch (e) {
      return { ok: false, error: `invalid JSON: ${(e as Error).message}` };
    }
  }
  if (!isObj(raw)) return { ok: false, error: 'message must be an object' };
  if (raw.version !== A2UI_VERSION) return { ok: false, error: `unsupported version: ${String(raw.version)}` };
  const present = KINDS.filter((k) => k in raw);
  if (present.length !== 1) return { ok: false, error: `expected exactly one of ${KINDS.join(', ')}` };
  const kind = present[0];
  const body = raw[kind];
  if (!isObj(body) || typeof body.surfaceId !== 'string' || !body.surfaceId) {
    return { ok: false, error: `${kind}.surfaceId must be a non-empty string` };
  }
  switch (kind) {
    case 'createSurface':
      if (typeof body.catalogId !== 'string' || !body.catalogId) return { ok: false, error: 'createSurface.catalogId required' };
      break;
    case 'updateComponents': {
      if (!Array.isArray(body.components)) return { ok: false, error: 'updateComponents.components must be an array' };
      for (const [i, c] of body.components.entries()) {
        if (!isObj(c) || typeof c.id !== 'string' || !c.id || typeof c.component !== 'string' || !c.component) {
          return { ok: false, error: `updateComponents.components[${i}] needs string id and component` };
        }
      }
      break;
    }
    case 'updateDataModel':
      if (body.path !== undefined && (typeof body.path !== 'string' || (body.path !== '' && !body.path.startsWith('/')))) {
        return { ok: false, error: 'updateDataModel.path must be a JSON Pointer' };
      }
      break;
  }
  return { ok: true, message: raw as unknown as ServerMessage };
}

/** Split a JSONL stream chunk into parsed messages; blank lines are skipped. */
export function parseJsonl(text: string): ParseResult[] {
  return text
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter(Boolean)
    .map((l) => parseServerMessage(l));
}

// ── Reducer ──────────────────────────────────────────────────────────────────

/** Fold one server message into the surfaces map. Returns the same object when nothing changed.
 *  Messages for unknown surfaces (other than createSurface) are ignored. */
export function reduceSurfaces(state: SurfacesState, msg: ServerMessage): SurfacesState {
  if ('createSurface' in msg) {
    const { surfaceId, catalogId, theme, sendDataModel } = msg.createSurface;
    const prev = state[surfaceId];
    return {
      ...state,
      [surfaceId]: {
        surfaceId,
        catalogId,
        theme,
        sendDataModel: !!sendDataModel,
        // Re-creating keeps nothing: a new surface starts empty.
        components: {},
        dataModel: {},
        revision: (prev?.revision ?? 0) + 1,
      },
    };
  }
  if ('deleteSurface' in msg) {
    const id = msg.deleteSurface.surfaceId;
    if (!(id in state)) return state;
    const { [id]: _gone, ...rest } = state;
    void _gone;
    return rest;
  }
  if ('updateComponents' in msg) {
    const { surfaceId, components } = msg.updateComponents;
    const surface = state[surfaceId];
    if (!surface || components.length === 0) return state;
    const next = { ...surface.components };
    for (const c of components) next[c.id] = c; // upsert by id (full replace of that node)
    return { ...state, [surfaceId]: { ...surface, components: next, revision: surface.revision + 1 } };
  }
  if ('updateDataModel' in msg) {
    const { surfaceId, path, value } = msg.updateDataModel;
    const surface = state[surfaceId];
    if (!surface) return state;
    const dataModel = applyDataModelUpdate(surface.dataModel, path, value);
    if (dataModel === surface.dataModel) return state;
    return { ...state, [surfaceId]: { ...surface, dataModel, revision: surface.revision + 1 } };
  }
  return state;
}

/** Apply many messages in order (e.g. a replayed JSONL log). */
export function reduceAll(state: SurfacesState, msgs: Iterable<ServerMessage>): SurfacesState {
  let s = state;
  for (const m of msgs) s = reduceSurfaces(s, m);
  return s;
}

export function applyDataModelUpdate(model: JsonValue, path: string | undefined, value: JsonValue | undefined): JsonValue {
  const p = path === undefined || path === '' ? '/' : path;
  if (value === undefined) {
    if (p === '/') return {};
    return removePointer(model, p) ?? {};
  }
  return setPointer(model, p, value);
}

/** Local two-way binding: an input wrote `value` at `path` (resolved against `scope`). */
export function writeBinding(state: SurfacesState, surfaceId: string, path: string, value: JsonValue, scope = '/'): SurfacesState {
  return reduceSurfaces(state, {
    version: A2UI_VERSION,
    updateDataModel: { surfaceId, path: resolvePath(path, scope), value },
  });
}

// ── Resolution ───────────────────────────────────────────────────────────────

export type FunctionImpl = (args: Record<string, JsonValue | undefined>) => JsonValue | undefined;

/** Client-side functions agents may call. Unknown names resolve to undefined. */
export const DEFAULT_FUNCTIONS: Record<string, FunctionImpl> = {
  required: ({ value }) => value !== undefined && value !== null && value !== '' && !(Array.isArray(value) && value.length === 0),
  regex: ({ value, pattern }) => {
    if (typeof value !== 'string' || typeof pattern !== 'string') return false;
    try {
      return new RegExp(pattern).test(value);
    } catch {
      return false;
    }
  },
  length: ({ value, min, max }) => {
    const n = typeof value === 'string' || Array.isArray(value) ? value.length : 0;
    return (typeof min !== 'number' || n >= min) && (typeof max !== 'number' || n <= max);
  },
  not: ({ value }) => !value,
  and: ({ values }) => Array.isArray(values) && values.every(Boolean),
  or: ({ values }) => Array.isArray(values) && values.some(Boolean),
  formatString: ({ value }) => (value === undefined || value === null ? '' : typeof value === 'object' ? JSON.stringify(value) : String(value)),
};

/** Resolve a literal / `{path}` binding / `{call}` against a data model and template scope. */
export function resolveDynamic(
  value: DynamicValue | undefined,
  model: JsonValue,
  scope = '/',
  fns: Record<string, FunctionImpl> = DEFAULT_FUNCTIONS,
): JsonValue | undefined {
  if (value === undefined) return undefined;
  if (isDataBinding(value)) return getPointer(model, resolvePath(value.path, scope));
  if (isFunctionCall(value)) {
    const impl = Object.prototype.hasOwnProperty.call(fns, value.call) ? fns[value.call] : undefined;
    if (!impl) return undefined;
    const args: Record<string, JsonValue | undefined> = {};
    for (const [k, v] of Object.entries(value.args ?? {})) {
      args[k] = Array.isArray(v) ? v.map((x) => resolveDynamic(x, model, scope, fns) ?? null) : resolveDynamic(v, model, scope, fns);
    }
    return impl(args);
  }
  return value as JsonValue;
}

export function resolveString(value: DynamicValue | undefined, model: JsonValue, scope = '/'): string {
  const v = resolveDynamic(value, model, scope);
  if (v === undefined || v === null) return '';
  return typeof v === 'object' ? JSON.stringify(v) : String(v);
}

/** The data path a two-way-bound prop writes to, or undefined when it is a literal. */
export function bindingPath(value: DynamicValue | undefined, scope = '/'): string | undefined {
  return isDataBinding(value) ? resolvePath(value.path, scope) : undefined;
}

export interface ResolvedChild {
  id: string;
  /** Data scope the child resolves relative paths against. */
  scope: string;
  /** Stable React key (template items get one per data item). */
  key: string;
}

/** Expand a static id list or a `{path, componentId}` template into concrete children. */
export function resolveChildren(children: ChildList | undefined, model: JsonValue, scope = '/'): ResolvedChild[] {
  if (!children) return [];
  if (Array.isArray(children)) return children.map((id) => ({ id, scope, key: id }));
  if (!isChildTemplate(children)) return [];
  const listPath = resolvePath(children.path, scope);
  const list = getPointer(model, listPath);
  const keys = Array.isArray(list)
    ? list.map((_, i) => i)
    : list !== null && typeof list === 'object'
      ? Object.keys(list)
      : [];
  return keys.map((k) => {
    const itemScope = joinPointer(listPath, k);
    return { id: children.componentId, scope: itemScope, key: `${children.componentId}@${itemScope}` };
  });
}

/** Ids reachable from root, guarding against cycles (agents can stream bad graphs). */
export function reachableIds(surface: SurfaceState, rootId = ROOT_COMPONENT_ID): Set<string> {
  const seen = new Set<string>();
  const stack = [rootId];
  while (stack.length) {
    const id = stack.pop()!;
    if (seen.has(id)) continue;
    const c = surface.components[id];
    if (!c) continue;
    seen.add(id);
    stack.push(...childIdsOf(c));
  }
  return seen;
}

/** Static child ids a component references (templates contribute their componentId). */
export function childIdsOf(c: AnyComponent): string[] {
  const out: string[] = [];
  const p = c as Record<string, unknown>;
  const children = p.children;
  if (Array.isArray(children)) out.push(...children.filter((x): x is string => typeof x === 'string'));
  else if (isChildTemplate(children)) out.push(children.componentId);
  for (const k of ['child', 'trigger', 'content']) if (typeof p[k] === 'string') out.push(p[k] as string);
  if (Array.isArray(p.tabs)) for (const t of p.tabs) if (isObj(t) && typeof t.child === 'string') out.push(t.child);
  return out;
}

/** True once the surface has a root component to render. */
export function isRenderable(surface: SurfaceState | undefined): surface is SurfaceState {
  return !!surface && ROOT_COMPONENT_ID in surface.components;
}

// ── Actions ──────────────────────────────────────────────────────────────────

/** Build the client → agent message for an event action fired by `sourceComponentId`. */
export function buildActionMessage(
  surface: SurfaceState,
  sourceComponentId: string,
  action: EventAction,
  scope = '/',
  extraContext: JsonObject = {},
  now: Date = new Date(),
): ActionMessage {
  const context: JsonObject = {};
  for (const [k, v] of Object.entries(action.event.context ?? {})) {
    const r = resolveDynamic(v, surface.dataModel, scope);
    if (r !== undefined) context[k] = r;
  }
  Object.assign(context, extraContext);
  const msg: ActionMessage = {
    version: A2UI_VERSION,
    action: {
      name: action.event.name,
      surfaceId: surface.surfaceId,
      sourceComponentId,
      timestamp: now.toISOString(),
      context,
    },
  };
  if (surface.sendDataModel) msg.dataModel = surface.dataModel;
  return msg;
}

/** Evaluate `checks` on an input/button; returns the failing messages (empty = valid). */
export function failedChecks(
  checks: { condition: DynamicValue; message: string }[] | undefined,
  model: JsonValue,
  scope = '/',
): string[] {
  if (!checks) return [];
  return checks.filter((c) => !resolveDynamic(c.condition, model, scope)).map((c) => c.message);
}
