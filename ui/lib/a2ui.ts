/**
 * A2UI v0.9 TypeScript protocol types, RFC 6901 JSON-Pointer helpers,
 * surface state reducer, and action dispatcher for Relie.
 */

export type A2uiVersion = 'v0.9' | (string & {});

/** Dynamic value in A2UI v0.9: either a literal or a JSON-Pointer binding `{ path }`. */
export type DynamicValue<T = unknown> =
  | T
  | { path: string }
  | { literalString: string }
  | { literalNumber: number }
  | { literalBoolean: boolean }
  | { literalArray: unknown[] };

export type DynamicString = DynamicValue<string>;
export type DynamicNumber = DynamicValue<number>;
export type DynamicBoolean = DynamicValue<boolean>;
export type DynamicStringList = DynamicValue<string[]>;

export interface A2uiActionContextItem {
  key: string;
  value: DynamicValue;
}

export interface A2uiAction {
  name?: string;
  event?: {
    name: string;
    context?: Record<string, DynamicValue> | A2uiActionContextItem[];
  };
  context?: Record<string, DynamicValue> | A2uiActionContextItem[];
}

export interface A2uiCheckRule {
  condition?: unknown;
  message: string;
}

export type A2uiChildren =
  | string[]
  | {
      componentId: string;
      path: string;
    };

export interface A2uiComponentBase {
  id: string;
  component: string;
  weight?: number;
  accessibility?: {
    label?: DynamicString;
    description?: DynamicString;
  };
  [key: string]: unknown;
}

export interface A2uiTextComponent extends A2uiComponentBase {
  component: 'Text';
  text: DynamicString;
  variant?: 'h1' | 'h2' | 'h3' | 'h4' | 'h5' | 'caption' | 'body';
}

export interface A2uiImageComponent extends A2uiComponentBase {
  component: 'Image';
  url: DynamicString;
  fit?: 'contain' | 'cover' | 'fill' | 'none' | 'scaleDown';
  variant?: 'icon' | 'avatar' | 'smallFeature' | 'mediumFeature' | 'largeFeature' | 'header';
  alt?: DynamicString;
}

export interface A2uiIconComponent extends A2uiComponentBase {
  component: 'Icon';
  name: DynamicString | { path: string };
}

export interface A2uiVideoComponent extends A2uiComponentBase {
  component: 'Video';
  url: DynamicString;
}

export interface A2uiAudioPlayerComponent extends A2uiComponentBase {
  component: 'AudioPlayer';
  url: DynamicString;
  description?: DynamicString;
}

export interface A2uiDividerComponent extends A2uiComponentBase {
  component: 'Divider';
  axis?: 'horizontal' | 'vertical';
}

export interface A2uiRowComponent extends A2uiComponentBase {
  component: 'Row';
  children: A2uiChildren;
  justify?: 'start' | 'center' | 'end' | 'spaceBetween' | 'spaceAround' | 'spaceEvenly' | 'stretch';
  align?: 'start' | 'center' | 'end' | 'stretch';
  wrap?: boolean;
}

export interface A2uiColumnComponent extends A2uiComponentBase {
  component: 'Column';
  children: A2uiChildren;
  justify?: 'start' | 'center' | 'end' | 'spaceBetween' | 'spaceAround' | 'spaceEvenly' | 'stretch';
  align?: 'start' | 'center' | 'end' | 'stretch';
}

export interface A2uiListComponent extends A2uiComponentBase {
  component: 'List';
  children: A2uiChildren;
  direction?: 'vertical' | 'horizontal';
  align?: 'start' | 'center' | 'end' | 'stretch';
}

export interface A2uiCardComponent extends A2uiComponentBase {
  component: 'Card';
  child?: string;
  children?: A2uiChildren;
}

export interface A2uiTabItem {
  title: DynamicString;
  child: string;
}

export interface A2uiTabsComponent extends A2uiComponentBase {
  component: 'Tabs';
  tabs?: A2uiTabItem[];
  tabItems?: A2uiTabItem[];
}

export interface A2uiModalComponent extends A2uiComponentBase {
  component: 'Modal';
  trigger?: string;
  entryPointChild?: string;
  content?: string;
  contentChild?: string;
}

export interface A2uiButtonComponent extends A2uiComponentBase {
  component: 'Button';
  child?: string;
  label?: DynamicString;
  variant?: 'primary' | 'borderless' | 'default';
  action?: A2uiAction;
  checks?: A2uiCheckRule[];
}

export interface A2uiTextFieldComponent extends A2uiComponentBase {
  component: 'TextField';
  label?: DynamicString;
  value?: DynamicString;
  text?: DynamicString;
  placeholder?: DynamicString;
  variant?: 'shortText' | 'longText' | 'number' | 'obscured';
  validationRegexp?: string;
  checks?: A2uiCheckRule[];
}

export interface A2uiCheckBoxComponent extends A2uiComponentBase {
  component: 'CheckBox';
  label: DynamicString;
  value: DynamicBoolean;
  checks?: A2uiCheckRule[];
}

export interface A2uiChoiceOption {
  label: DynamicString;
  value: string;
}

export interface A2uiChoicePickerComponent extends A2uiComponentBase {
  component: 'ChoicePicker';
  label?: DynamicString;
  options: A2uiChoiceOption[];
  value: DynamicStringList | DynamicString;
  variant?: 'mutuallyExclusive' | 'multipleSelection';
  displayStyle?: 'checkbox' | 'chips';
  checks?: A2uiCheckRule[];
}

export interface A2uiDateTimeInputComponent extends A2uiComponentBase {
  component: 'DateTimeInput';
  label?: DynamicString;
  value: DynamicString;
  enableDate?: boolean;
  enableTime?: boolean;
  min?: string;
  max?: string;
  checks?: A2uiCheckRule[];
}

export interface A2uiSliderComponent extends A2uiComponentBase {
  component: 'Slider';
  label?: DynamicString;
  value: DynamicNumber;
  min?: number;
  max?: number;
  step?: number;
  checks?: A2uiCheckRule[];
}

/* ── Relie Custom Catalog Extensions ───────────────────────────────────────── */

export interface RelieFileLinkComponent extends A2uiComponentBase {
  component: 'FileLink';
  path: DynamicString;
  label?: DynamicString;
  line?: number;
}

export interface RelieGoalBadgeComponent extends A2uiComponentBase {
  component: 'GoalBadge';
  goalId: number | DynamicNumber;
  title?: DynamicString;
  status?: DynamicString;
  project?: DynamicString;
}

export interface RelieDiffSnippetComponent extends A2uiComponentBase {
  component: 'DiffSnippet';
  path?: DynamicString;
  title?: DynamicString;
  diff: DynamicString;
  maxLines?: number;
}

export interface RelieApprovalBarComponent extends A2uiComponentBase {
  component: 'ApprovalBar';
  title?: DynamicString;
  approvalId?: DynamicString;
  allowLabel?: DynamicString;
  denyLabel?: DynamicString;
  askLabel?: DynamicString;
  allowAction?: string;
  denyAction?: string;
  askAction?: string;
  showAsk?: boolean;
  status?: DynamicString;
}

export type A2uiComponentNode =
  | A2uiTextComponent
  | A2uiImageComponent
  | A2uiIconComponent
  | A2uiVideoComponent
  | A2uiAudioPlayerComponent
  | A2uiDividerComponent
  | A2uiRowComponent
  | A2uiColumnComponent
  | A2uiListComponent
  | A2uiCardComponent
  | A2uiTabsComponent
  | A2uiModalComponent
  | A2uiButtonComponent
  | A2uiTextFieldComponent
  | A2uiCheckBoxComponent
  | A2uiChoicePickerComponent
  | A2uiDateTimeInputComponent
  | A2uiSliderComponent
  | RelieFileLinkComponent
  | RelieGoalBadgeComponent
  | RelieDiffSnippetComponent
  | RelieApprovalBarComponent
  | A2uiComponentBase;

/* ── Protocol Messages (v0.9) ──────────────────────────────────────────────── */

export interface CreateSurfacePayload {
  surfaceId: string;
  catalogId?: string;
  theme?: Record<string, unknown>;
  sendDataModel?: boolean;
}

export interface UpdateComponentsPayload {
  surfaceId: string;
  components: A2uiComponentNode[];
}

export interface UpdateDataModelPayload {
  surfaceId: string;
  path?: string;
  value?: unknown;
}

export interface DeleteSurfacePayload {
  surfaceId: string;
}

export interface CreateSurfaceMessage {
  version?: A2uiVersion;
  createSurface: CreateSurfacePayload;
}

export interface UpdateComponentsMessage {
  version?: A2uiVersion;
  updateComponents: UpdateComponentsPayload;
}

export interface UpdateDataModelMessage {
  version?: A2uiVersion;
  updateDataModel: UpdateDataModelPayload;
}

export interface DeleteSurfaceMessage {
  version?: A2uiVersion;
  deleteSurface: DeleteSurfacePayload;
}

export type A2uiMessage =
  | CreateSurfaceMessage
  | UpdateComponentsMessage
  | UpdateDataModelMessage
  | DeleteSurfaceMessage;

export interface A2uiUserAction {
  name: string;
  surfaceId: string;
  sourceComponentId: string;
  timestamp: string;
  context: Record<string, unknown>;
}

/* ── Surface State & Reducer ───────────────────────────────────────────────── */

export const A2UI_STANDARD_CATALOG_ID =
  'https://a2ui.org/specification/v0_9/standard_catalog.json';

export interface A2uiSurfaceState {
  surfaceId: string;
  catalogId: string;
  rootId: string;
  components: Record<string, A2uiComponentNode>;
  dataModel: Record<string, unknown>;
  theme?: Record<string, unknown>;
  sendDataModel?: boolean;
  updatedAt: number;
}

export type A2uiSurfacesState = Record<string, A2uiSurfaceState>;

export type A2uiReducerAction =
  | { type: 'message'; message: A2uiMessage }
  | { type: 'messages'; messages: A2uiMessage[] }
  | { type: 'setData'; surfaceId: string; path: string; value: unknown }
  | { type: 'removeSurface'; surfaceId: string }
  | { type: 'reset' };

/* ── RFC 6901 JSON-Pointer Helpers ─────────────────────────────────────────── */

export function parseJsonPointer(pointer: string): string[] {
  if (!pointer || pointer === '/') return [];
  const normalized = pointer.startsWith('/') ? pointer.slice(1) : pointer;
  if (!normalized) return [];
  return normalized.split('/').map((seg) => seg.replace(/~1/g, '/').replace(/~0/g, '~'));
}

export function getByPointer(root: unknown, pointer: string): unknown {
  if (!pointer || pointer === '/') return root;
  const segments = parseJsonPointer(pointer);
  let cur: unknown = root;
  for (const seg of segments) {
    if (cur === null || cur === undefined) return undefined;
    if (Array.isArray(cur)) {
      const idx = Number(seg);
      if (!Number.isInteger(idx) || idx < 0 || idx >= cur.length) return undefined;
      cur = cur[idx];
    } else if (typeof cur === 'object') {
      cur = (cur as Record<string, unknown>)[seg];
    } else {
      return undefined;
    }
  }
  return cur;
}

function isPlainObject(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

export function setByPointer(
  root: Record<string, unknown>,
  pointer: string,
  value: unknown,
): Record<string, unknown> {
  if (!pointer || pointer === '/') {
    return isPlainObject(value) ? { ...value } : root;
  }
  const segments = parseJsonPointer(pointer);
  if (segments.length === 0) return isPlainObject(value) ? { ...value } : root;

  const setAt = (node: unknown, depth: number): unknown => {
    const seg = segments[depth];
    const isLast = depth === segments.length - 1;
    const nextIsIndex = !isLast && /^\d+$/.test(segments[depth + 1]);

    if (Array.isArray(node)) {
      const copy = [...node];
      const idx = seg === '-' ? copy.length : Number(seg);
      if (!Number.isInteger(idx) || idx < 0) return copy;
      if (isLast) {
        copy[idx] = value;
      } else {
        const child = copy[idx] ?? (nextIsIndex ? [] : {});
        copy[idx] = setAt(child, depth + 1);
      }
      return copy;
    }

    const obj = isPlainObject(node) ? { ...node } : {};
    if (isLast) {
      obj[seg] = value;
    } else {
      const child = obj[seg] ?? (nextIsIndex ? [] : {});
      obj[seg] = setAt(child, depth + 1);
    }
    return obj;
  };

  const next = setAt(root, 0);
  return isPlainObject(next) ? next : root;
}

export function deleteByPointer(
  root: Record<string, unknown>,
  pointer: string,
): Record<string, unknown> {
  if (!pointer || pointer === '/') return {};
  const segments = parseJsonPointer(pointer);
  if (segments.length === 0) return {};

  const delAt = (node: unknown, depth: number): unknown => {
    const seg = segments[depth];
    const isLast = depth === segments.length - 1;

    if (Array.isArray(node)) {
      const idx = Number(seg);
      if (!Number.isInteger(idx) || idx < 0 || idx >= node.length) return node;
      const copy = [...node];
      if (isLast) {
        copy.splice(idx, 1);
      } else {
        copy[idx] = delAt(copy[idx], depth + 1);
      }
      return copy;
    }

    if (!isPlainObject(node) || !(seg in node)) return node;
    const obj = { ...node };
    if (isLast) {
      delete obj[seg];
    } else {
      obj[seg] = delAt(obj[seg], depth + 1);
    }
    return obj;
  };

  const next = delAt(root, 0);
  return isPlainObject(next) ? next : root;
}

/** Resolve a literal, `{ path }`, or legacy v0.8 `{ literal* }` value against a surface's dataModel. */
export function resolveDynamicValue<T = unknown>(
  val: unknown,
  dataModel: Record<string, unknown>,
): T | undefined {
  if (val === null || val === undefined) return undefined;
  if (typeof val === 'object' && !Array.isArray(val)) {
    const obj = val as Record<string, unknown>;
    if (typeof obj.path === 'string') {
      return getByPointer(dataModel, obj.path) as T | undefined;
    }
    if ('literalString' in obj) return obj.literalString as T;
    if ('literalNumber' in obj) return obj.literalNumber as T;
    if ('literalBoolean' in obj) return obj.literalBoolean as T;
    if ('literalArray' in obj) return obj.literalArray as T;
  }
  return val as T;
}

/** Extract the JSON-Pointer path if the dynamic value is a `{ path }` binding. */
export function getBindingPath(val: unknown): string | null {
  if (typeof val === 'object' && val !== null && !Array.isArray(val)) {
    const p = (val as Record<string, unknown>).path;
    if (typeof p === 'string' && p.length > 0) return p;
  }
  return null;
}

/** Resolve action context (object map or key/value array) against `dataModel`. */
export function resolveActionContext(
  context: Record<string, DynamicValue> | A2uiActionContextItem[] | undefined,
  dataModel: Record<string, unknown>,
): Record<string, unknown> {
  if (!context) return {};
  const out: Record<string, unknown> = {};
  if (Array.isArray(context)) {
    for (const item of context) {
      if (item && typeof item.key === 'string') {
        out[item.key] = resolveDynamicValue(item.value, dataModel);
      }
    }
    return out;
  }
  for (const [k, v] of Object.entries(context)) {
    out[k] = resolveDynamicValue(v, dataModel);
  }
  return out;
}

/* ── Surface Reducer ───────────────────────────────────────────────────────── */

function createEmptySurface(
  surfaceId: string,
  opts?: Partial<CreateSurfacePayload>,
): A2uiSurfaceState {
  return {
    surfaceId,
    catalogId: opts?.catalogId || A2UI_STANDARD_CATALOG_ID,
    rootId: 'root',
    components: {},
    dataModel: {},
    theme: opts?.theme,
    sendDataModel: opts?.sendDataModel,
    updatedAt: Date.now(),
  };
}

export function applyA2uiMessage(
  state: A2uiSurfacesState,
  message: A2uiMessage,
): A2uiSurfacesState {
  if ('createSurface' in message && message.createSurface) {
    const p = message.createSurface;
    const prev = state[p.surfaceId];
    return {
      ...state,
      [p.surfaceId]: {
        ...(prev ?? createEmptySurface(p.surfaceId, p)),
        catalogId: p.catalogId || prev?.catalogId || A2UI_STANDARD_CATALOG_ID,
        theme: p.theme ?? prev?.theme,
        sendDataModel: p.sendDataModel ?? prev?.sendDataModel,
        updatedAt: Date.now(),
      },
    };
  }

  if ('updateComponents' in message && message.updateComponents) {
    const p = message.updateComponents;
    const prev = state[p.surfaceId] ?? createEmptySurface(p.surfaceId);
    const nextComponents = { ...prev.components };
    let rootId = prev.rootId;

    for (const comp of p.components) {
      if (!comp || typeof comp.id !== 'string') continue;
      nextComponents[comp.id] = comp;
      if (comp.id === 'root') {
        rootId = 'root';
      } else if (!nextComponents[rootId] && p.components.length > 0) {
        rootId = p.components[0].id;
      }
    }

    return {
      ...state,
      [p.surfaceId]: {
        ...prev,
        rootId,
        components: nextComponents,
        updatedAt: Date.now(),
      },
    };
  }

  if ('updateDataModel' in message && message.updateDataModel) {
    const p = message.updateDataModel;
    const prev = state[p.surfaceId] ?? createEmptySurface(p.surfaceId);
    const path = p.path ?? '/';
    const nextDataModel =
      p.value === undefined
        ? deleteByPointer(prev.dataModel, path)
        : setByPointer(prev.dataModel, path, p.value);

    return {
      ...state,
      [p.surfaceId]: {
        ...prev,
        dataModel: nextDataModel,
        updatedAt: Date.now(),
      },
    };
  }

  if ('deleteSurface' in message && message.deleteSurface) {
    const { surfaceId } = message.deleteSurface;
    if (!(surfaceId in state)) return state;
    const next = { ...state };
    delete next[surfaceId];
    return next;
  }

  return state;
}

export function surfacesReducer(
  state: A2uiSurfacesState,
  action: A2uiReducerAction,
): A2uiSurfacesState {
  switch (action.type) {
    case 'message':
      return applyA2uiMessage(state, action.message);
    case 'messages': {
      let next = state;
      for (const msg of action.messages) {
        next = applyA2uiMessage(next, msg);
      }
      return next;
    }
    case 'setData': {
      const prev = state[action.surfaceId];
      if (!prev) return state;
      return {
        ...state,
        [action.surfaceId]: {
          ...prev,
          dataModel: setByPointer(prev.dataModel, action.path, action.value),
          updatedAt: Date.now(),
        },
      };
    }
    case 'removeSurface': {
      if (!(action.surfaceId in state)) return state;
      const next = { ...state };
      delete next[action.surfaceId];
      return next;
    }
    case 'reset':
      return {};
  }
}

/* ── Action Dispatcher ─────────────────────────────────────────────────────── */

export interface PostSurfaceActionResult {
  ok: boolean;
  status: number;
  error?: string;
  data?: unknown;
}

/**
 * Post an A2UI `userAction` to Relie's backend endpoint
 * `POST /api/surfaces/{id}/action`.
 */
export async function postSurfaceAction(
  surfaceId: string,
  action: Omit<A2uiUserAction, 'surfaceId' | 'timestamp'> & { timestamp?: string },
  opts?: { signal?: AbortSignal; dataModel?: Record<string, unknown> },
): Promise<PostSurfaceActionResult> {
  const payload: {
    version: A2uiVersion;
    action: A2uiUserAction;
    dataModel?: Record<string, unknown>;
  } = {
    version: 'v0.9',
    action: {
      name: action.name,
      surfaceId,
      sourceComponentId: action.sourceComponentId,
      timestamp: action.timestamp ?? new Date().toISOString(),
      context: action.context ?? {},
    },
    ...(opts?.dataModel ? { dataModel: opts.dataModel } : {}),
  };

  try {
    const res = await fetch(`/api/surfaces/${encodeURIComponent(surfaceId)}/action`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(payload),
      signal: opts?.signal,
    });
    const text = await res.text();
    let data: unknown = undefined;
    if (text) {
      try {
        data = JSON.parse(text);
      } catch {
        data = text;
      }
    }
    if (!res.ok) {
      const errMsg =
        isPlainObject(data) && typeof data.error === 'string'
          ? data.error
          : `HTTP ${res.status}`;
      return { ok: false, status: res.status, error: errMsg, data };
    }
    return { ok: true, status: res.status, data };
  } catch (err) {
    return {
      ok: false,
      status: 0,
      error: err instanceof Error ? err.message : 'Network error',
    };
  }
}

/* ── SessionPanel Compatibility Exports ────────────────────────────────────── */

export type JsonValue = unknown;
export type SurfacesState = A2uiSurfacesState;
export type ActionMessage = A2uiUserAction;

export const EMPTY_SURFACES: SurfacesState = {};

/** Extract an A2UI message from a `/api/events` SSE payload, optionally filtered by session ID. */
export function extractSurfaceMessage(raw: unknown, sessionId?: string): A2uiMessage | null {
  if (!isPlainObject(raw) || raw.type !== 'a2ui') return null;
  if (sessionId !== undefined && raw.session !== sessionId) return null;
  const msg = raw.message;
  if (!isPlainObject(msg)) return null;
  if (
    'createSurface' in msg ||
    'updateComponents' in msg ||
    'updateDataModel' in msg ||
    'deleteSurface' in msg
  ) {
    return msg as unknown as A2uiMessage;
  }
  return null;
}

export function reduceSurfaces(state: SurfacesState, message: A2uiMessage): SurfacesState {
  return applyA2uiMessage(state, message);
}

export function writeBinding(
  state: SurfacesState,
  surfaceId: string,
  path: string,
  value: JsonValue,
): SurfacesState {
  return surfacesReducer(state, { type: 'setData', surfaceId, path, value });
}

export function isRenderable(surface: A2uiSurfaceState): boolean {
  return Boolean(surface.components && surface.components[surface.rootId]);
}
