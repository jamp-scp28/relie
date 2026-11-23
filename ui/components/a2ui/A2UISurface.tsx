'use client';

import React, { useMemo, useState } from 'react';
import {
  AlertCircle,
  AlertTriangle,
  Check,
  CheckCircle2,
  Clock,
  Edit3,
  FileCode,
  FileText,
  Folder,
  GitBranch,
  Info,
  Link2,
  Pause,
  Play,
  Plus,
  RefreshCw,
  Search,
  Send,
  Settings,
  ShieldQuestion,
  Sparkles,
  Target,
  Terminal,
  Trash2,
  X,
  type LucideIcon,
} from 'lucide-react';
import {
  getBindingPath,
  postSurfaceAction,
  resolveActionContext,
  resolveDynamicValue,
  setByPointer,
  type A2uiAction,
  type A2uiAudioPlayerComponent,
  type A2uiButtonComponent,
  type A2uiCardComponent,
  type A2uiCheckBoxComponent,
  type A2uiChildren,
  type A2uiChoicePickerComponent,
  type A2uiColumnComponent,
  type A2uiComponentNode,
  type A2uiDateTimeInputComponent,
  type A2uiDividerComponent,
  type A2uiIconComponent,
  type A2uiImageComponent,
  type A2uiListComponent,
  type A2uiModalComponent,
  type A2uiRowComponent,
  type A2uiSliderComponent,
  type A2uiSurfaceState,
  type A2uiTabsComponent,
  type A2uiTextComponent,
  type A2uiTextFieldComponent,
  type A2uiUserAction,
  type A2uiVideoComponent,
  type RelieApprovalBarComponent,
  type RelieDiffSnippetComponent,
  type RelieFileLinkComponent,
  type RelieGoalBadgeComponent,
} from '@/lib/a2ui';
import { renderMarkdown } from '@/lib/markdown';

export interface A2UISurfaceProps {
  surface: A2uiSurfaceState;
  className?: string;
  compact?: boolean;
  onDataChange?: (surfaceId: string, path: string, value: unknown) => void;
  onAction?: (action: A2uiUserAction) => Promise<void> | void;
  onOpenFile?: (path: string, line?: number) => void;
  onFocusGoal?: (goalId: number) => void;
}

const ICON_MAP: Record<string, LucideIcon> = {
  check: Check,
  checkcircle: CheckCircle2,
  done: CheckCircle2,
  alert: AlertCircle,
  error: AlertCircle,
  warning: AlertTriangle,
  info: Info,
  file: FileText,
  code: FileCode,
  folder: Folder,
  search: Search,
  settings: Settings,
  send: Send,
  close: X,
  x: X,
  plus: Plus,
  add: Plus,
  trash: Trash2,
  delete: Trash2,
  edit: Edit3,
  refresh: RefreshCw,
  play: Play,
  pause: Pause,
  sparkles: Sparkles,
  terminal: Terminal,
  git: GitBranch,
  goal: Target,
  target: Target,
  clock: Clock,
  link: Link2,
  question: ShieldQuestion,
  approval: ShieldQuestion,
};

const JUSTIFY_MAP: Record<string, string> = {
  start: 'justify-start',
  center: 'justify-center',
  end: 'justify-end',
  spaceBetween: 'justify-between',
  spaceAround: 'justify-around',
  spaceEvenly: 'justify-evenly',
  stretch: 'justify-stretch',
};

const ALIGN_MAP: Record<string, string> = {
  start: 'items-start',
  center: 'items-center',
  end: 'items-end',
  stretch: 'items-stretch',
};

function resolveIcon(name: string | undefined): LucideIcon {
  if (!name) return Info;
  const key = name.toLowerCase().replace(/[-_\s]/g, '');
  return ICON_MAP[key] ?? Info;
}

function asString(val: unknown, fallback = ''): string {
  if (typeof val === 'string') return val;
  if (typeof val === 'number' || typeof val === 'boolean') return String(val);
  return fallback;
}

function asNumber(val: unknown, fallback = 0): number {
  if (typeof val === 'number' && Number.isFinite(val)) return val;
  if (typeof val === 'string') {
    const n = Number(val);
    if (Number.isFinite(n)) return n;
  }
  return fallback;
}

function asBoolean(val: unknown, fallback = false): boolean {
  if (typeof val === 'boolean') return val;
  if (val === 'true') return true;
  if (val === 'false') return false;
  return fallback;
}

interface RenderCtx {
  surface: A2uiSurfaceState;
  dataModel: Record<string, unknown>;
  compact: boolean;
  busyId: string | null;
  error: string | null;
  setLocalVal: (path: string, value: unknown) => void;
  dispatchAction: (sourceId: string, action?: A2uiAction, fallbackName?: string, extra?: Record<string, unknown>) => Promise<void>;
  onOpenFile?: (path: string, line?: number) => void;
  onFocusGoal?: (goalId: number) => void;
}

export default function A2UISurface({
  surface,
  className = '',
  compact = false,
  onDataChange,
  onAction,
  onOpenFile,
  onFocusGoal,
}: A2UISurfaceProps) {
  const [localPatch, setLocalPatch] = useState<Record<string, unknown>>({});
  const [busyId, setBusyId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  // Merge surface.dataModel with localPatch so uncontrolled hosts still have two-way binding.
  const effectiveDataModel = useMemo(() => {
    let merged = surface.dataModel;
    for (const [path, val] of Object.entries(localPatch)) {
      merged = setByPointer(merged, path, val);
    }
    return merged;
  }, [surface.dataModel, localPatch]);

  const setLocalVal = (path: string, value: unknown) => {
    if (onDataChange) {
      onDataChange(surface.surfaceId, path, value);
    } else {
      setLocalPatch((prev) => ({ ...prev, [path]: value }));
    }
  };

  const dispatchAction = async (
    sourceId: string,
    action?: A2uiAction,
    fallbackName = 'action',
    extra?: Record<string, unknown>,
  ) => {
    const name = action?.event?.name ?? action?.name ?? fallbackName;
    const rawCtx = action?.event?.context ?? action?.context;
    const context = {
      ...resolveActionContext(rawCtx, effectiveDataModel),
      ...(extra ?? {}),
    };
    const userAction: A2uiUserAction = {
      name,
      surfaceId: surface.surfaceId,
      sourceComponentId: sourceId,
      timestamp: new Date().toISOString(),
      context,
    };

    setBusyId(sourceId);
    setError(null);
    try {
      if (onAction) {
        await onAction(userAction);
      } else {
        const res = await postSurfaceAction(surface.surfaceId, userAction, {
          dataModel: surface.sendDataModel ? effectiveDataModel : undefined,
        });
        if (!res.ok) {
          setError(res.error || 'Action failed');
        }
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Action failed');
    } finally {
      setBusyId(null);
    }
  };

  const rootNode = surface.components[surface.rootId];
  if (!rootNode) {
    return null;
  }

  const ctx: RenderCtx = {
    surface,
    dataModel: effectiveDataModel,
    compact,
    busyId,
    error,
    setLocalVal,
    dispatchAction,
    onOpenFile,
    onFocusGoal,
  };

  return (
    <div
      className={`a2ui-surface text-xs text-ink ${className}`}
      data-surface-id={surface.surfaceId}
    >
      <NodeRenderer nodeId={surface.rootId} ctx={ctx} visited={new Set()} />
      {error && (
        <p className="mt-1.5 text-[11px] text-red-600 dark:text-red-400">{error}</p>
      )}
    </div>
  );
}

function renderChildrenList(
  children: A2uiChildren | undefined,
  ctx: RenderCtx,
  visited: Set<string>,
): React.ReactNode {
  if (!children) return null;

  if (Array.isArray(children)) {
    return children.map((childId) => (
      <NodeRenderer key={childId} nodeId={childId} ctx={ctx} visited={visited} />
    ));
  }

  if (typeof children === 'object' && typeof children.path === 'string' && children.componentId) {
    const listVal = resolveDynamicValue<unknown[]>(children, ctx.dataModel);
    if (!Array.isArray(listVal)) return null;
    return listVal.map((item, idx) => {
      const itemData =
        typeof item === 'object' && item !== null && !Array.isArray(item)
          ? { ...ctx.dataModel, ...(item as Record<string, unknown>), $item: item, $index: idx }
          : { ...ctx.dataModel, $item: item, $index: idx };
      const itemCtx: RenderCtx = { ...ctx, dataModel: itemData };
      return (
        <NodeRenderer
          key={`${children.componentId}-${idx}`}
          nodeId={children.componentId}
          ctx={itemCtx}
          visited={visited}
        />
      );
    });
  }

  return null;
}

function NodeRenderer({
  nodeId,
  ctx,
  visited,
}: {
  nodeId: string;
  ctx: RenderCtx;
  visited: Set<string>;
}) {
  if (visited.has(nodeId)) return null;
  const node = ctx.surface.components[nodeId];
  if (!node) return null;

  const nextVisited = new Set(visited);
  nextVisited.add(nodeId);

  const flexStyle =
    typeof node.weight === 'number' && node.weight > 0
      ? { flex: node.weight }
      : undefined;

  const content = renderComponent(node, ctx, nextVisited);
  if (!flexStyle) return <>{content}</>;
  return <div style={flexStyle}>{content}</div>;
}

function renderComponent(
  node: A2uiComponentNode,
  ctx: RenderCtx,
  visited: Set<string>,
): React.ReactNode {
  switch (node.component) {
    case 'Text':
      return <TextNode node={node as A2uiTextComponent} ctx={ctx} />;
    case 'Image':
      return <ImageNode node={node as A2uiImageComponent} ctx={ctx} />;
    case 'Icon':
      return <IconNode node={node as A2uiIconComponent} ctx={ctx} />;
    case 'Video':
      return <VideoNode node={node as A2uiVideoComponent} ctx={ctx} />;
    case 'AudioPlayer':
      return <AudioNode node={node as A2uiAudioPlayerComponent} ctx={ctx} />;
    case 'Divider':
      return <DividerNode node={node as A2uiDividerComponent} />;
    case 'Row':
      return <RowNode node={node as A2uiRowComponent} ctx={ctx} visited={visited} />;
    case 'Column':
      return <ColumnNode node={node as A2uiColumnComponent} ctx={ctx} visited={visited} />;
    case 'List':
      return <ListNode node={node as A2uiListComponent} ctx={ctx} visited={visited} />;
    case 'Card':
      return <CardNode node={node as A2uiCardComponent} ctx={ctx} visited={visited} />;
    case 'Tabs':
      return <TabsNode node={node as A2uiTabsComponent} ctx={ctx} visited={visited} />;
    case 'Modal':
      return <ModalNode node={node as A2uiModalComponent} ctx={ctx} visited={visited} />;
    case 'Button':
      return <ButtonNode node={node as A2uiButtonComponent} ctx={ctx} visited={visited} />;
    case 'TextField':
      return <TextFieldNode node={node as A2uiTextFieldComponent} ctx={ctx} />;
    case 'CheckBox':
      return <CheckBoxNode node={node as A2uiCheckBoxComponent} ctx={ctx} />;
    case 'ChoicePicker':
      return <ChoicePickerNode node={node as A2uiChoicePickerComponent} ctx={ctx} />;
    case 'DateTimeInput':
      return <DateTimeNode node={node as A2uiDateTimeInputComponent} ctx={ctx} />;
    case 'Slider':
      return <SliderNode node={node as A2uiSliderComponent} ctx={ctx} />;
    case 'FileLink':
      return <FileLinkNode node={node as RelieFileLinkComponent} ctx={ctx} />;
    case 'GoalBadge':
      return <GoalBadgeNode node={node as RelieGoalBadgeComponent} ctx={ctx} />;
    case 'DiffSnippet':
      return <DiffSnippetNode node={node as RelieDiffSnippetComponent} ctx={ctx} />;
    case 'ApprovalBar':
      return <ApprovalBarNode node={node as RelieApprovalBarComponent} ctx={ctx} />;
    default:
      return (
        <div className="rounded-lg border border-line bg-paper/60 px-2.5 py-1.5 text-[11px] text-muted">
          Unsupported component: <code className="font-mono">{node.component}</code>
        </div>
      );
  }
}

/* ── Basic Catalog Components ──────────────────────────────────────────────── */

function TextNode({ node, ctx }: { node: A2uiTextComponent; ctx: RenderCtx }) {
  const raw = asString(resolveDynamicValue(node.text, ctx.dataModel));
  const variant = node.variant ?? 'body';

  if (variant === 'h1') return <h1 className="text-base font-bold text-ink">{raw}</h1>;
  if (variant === 'h2') return <h2 className="text-sm font-bold text-ink">{raw}</h2>;
  if (variant === 'h3') return <h3 className="text-xs font-semibold text-ink">{raw}</h3>;
  if (variant === 'h4' || variant === 'h5') {
    return <h4 className="text-[11px] font-semibold uppercase tracking-wide text-muted">{raw}</h4>;
  }
  if (variant === 'caption') {
    return <p className="text-[11px] text-muted leading-snug">{raw}</p>;
  }

  const html = useMemo(() => renderMarkdown(raw), [raw]);
  return (
    <div
      className="a2ui-markdown text-xs text-ink leading-relaxed [&_p]:my-1 [&_p:first-child]:mt-0 [&_p:last-child]:mb-0 [&_code]:font-mono [&_code]:text-[11px] [&_code]:bg-paper [&_code]:px-1 [&_code]:py-0.5 [&_code]:rounded [&_ul]:list-disc [&_ul]:pl-4 [&_ol]:list-decimal [&_ol]:pl-4"
      dangerouslySetInnerHTML={{ __html: html }}
    />
  );
}

function ImageNode({ node, ctx }: { node: A2uiImageComponent; ctx: RenderCtx }) {
  const url = asString(resolveDynamicValue(node.url, ctx.dataModel));
  const alt = asString(resolveDynamicValue(node.alt, ctx.dataModel), '');
  if (!url) return null;

  const sizeClass: Record<string, string> = {
    icon: 'w-5 h-5 rounded',
    avatar: 'w-8 h-8 rounded-full',
    smallFeature: 'w-16 h-16 rounded-lg',
    mediumFeature: 'w-full max-h-48 rounded-xl',
    largeFeature: 'w-full max-h-72 rounded-xl',
    header: 'w-full max-h-36 rounded-xl',
  };
  const fitClass: Record<string, string> = {
    contain: 'object-contain',
    cover: 'object-cover',
    fill: 'object-fill',
    none: 'object-none',
    scaleDown: 'object-scale-down',
  };

  return (
    // eslint-disable-next-line @next/next/no-img-element
    <img
      src={url}
      alt={alt}
      className={`border border-line bg-paper ${sizeClass[node.variant ?? 'mediumFeature'] ?? 'max-h-48 rounded-xl'} ${fitClass[node.fit ?? 'cover'] ?? 'object-cover'}`}
    />
  );
}

function IconNode({ node, ctx }: { node: A2uiIconComponent; ctx: RenderCtx }) {
  const name = asString(resolveDynamicValue(node.name, ctx.dataModel));
  const IconComp = resolveIcon(name);
  return <IconComp className="w-4 h-4 text-azure shrink-0" aria-label={name} />;
}

function VideoNode({ node, ctx }: { node: A2uiVideoComponent; ctx: RenderCtx }) {
  const url = asString(resolveDynamicValue(node.url, ctx.dataModel));
  if (!url) return null;
  return <video controls src={url} className="w-full max-h-60 rounded-xl border border-line bg-black" />;
}

function AudioNode({ node, ctx }: { node: A2uiAudioPlayerComponent; ctx: RenderCtx }) {
  const url = asString(resolveDynamicValue(node.url, ctx.dataModel));
  const desc = asString(resolveDynamicValue(node.description, ctx.dataModel));
  if (!url) return null;
  return (
    <div className="space-y-1">
      {desc && <p className="text-[11px] text-muted">{desc}</p>}
      <audio controls src={url} className="w-full h-8" />
    </div>
  );
}

function DividerNode({ node }: { node: A2uiDividerComponent }) {
  if (node.axis === 'vertical') {
    return <div className="w-px self-stretch bg-line mx-1" />;
  }
  return <hr className="border-0 border-t border-line my-1.5" />;
}

function RowNode({
  node,
  ctx,
  visited,
}: {
  node: A2uiRowComponent;
  ctx: RenderCtx;
  visited: Set<string>;
}) {
  const justify = JUSTIFY_MAP[node.justify ?? 'start'] ?? 'justify-start';
  const align = ALIGN_MAP[node.align ?? 'center'] ?? 'items-center';
  const wrap = node.wrap ? 'flex-wrap' : '';
  return (
    <div className={`flex flex-row gap-2 ${justify} ${align} ${wrap}`}>
      {renderChildrenList(node.children, ctx, visited)}
    </div>
  );
}

function ColumnNode({
  node,
  ctx,
  visited,
}: {
  node: A2uiColumnComponent;
  ctx: RenderCtx;
  visited: Set<string>;
}) {
  const justify = JUSTIFY_MAP[node.justify ?? 'start'] ?? 'justify-start';
  const align = ALIGN_MAP[node.align ?? 'stretch'] ?? 'items-stretch';
  return (
    <div className={`flex flex-col ${ctx.compact ? 'gap-1.5' : 'gap-2'} ${justify} ${align}`}>
      {renderChildrenList(node.children, ctx, visited)}
    </div>
  );
}

function ListNode({
  node,
  ctx,
  visited,
}: {
  node: A2uiListComponent;
  ctx: RenderCtx;
  visited: Set<string>;
}) {
  const horiz = node.direction === 'horizontal';
  const align = ALIGN_MAP[node.align ?? 'stretch'] ?? 'items-stretch';
  return (
    <div
      className={`flex ${horiz ? 'flex-row overflow-x-auto gap-2' : 'flex-col gap-1.5'} ${align}`}
    >
      {renderChildrenList(node.children, ctx, visited)}
    </div>
  );
}

function CardNode({
  node,
  ctx,
  visited,
}: {
  node: A2uiCardComponent;
  ctx: RenderCtx;
  visited: Set<string>;
}) {
  return (
    <div
      className={`rounded-xl border border-line bg-card ${
        ctx.compact ? 'p-2.5' : 'p-3'
      } shadow-xs space-y-2`}
    >
      {node.child && <NodeRenderer nodeId={node.child} ctx={ctx} visited={visited} />}
      {node.children && renderChildrenList(node.children, ctx, visited)}
    </div>
  );
}

function TabsNode({
  node,
  ctx,
  visited,
}: {
  node: A2uiTabsComponent;
  ctx: RenderCtx;
  visited: Set<string>;
}) {
  const items = node.tabItems ?? node.tabs ?? [];
  const [active, setActive] = useState(0);
  if (items.length === 0) return null;
  const current = items[Math.min(active, items.length - 1)];

  return (
    <div className="space-y-2">
      <div className="flex items-center gap-1 border-b border-line pb-1 overflow-x-auto">
        {items.map((tab, idx) => {
          const title = asString(resolveDynamicValue(tab.title, ctx.dataModel), `Tab ${idx + 1}`);
          const on = idx === active;
          return (
            <button
              key={`${tab.child}-${idx}`}
              type="button"
              onClick={() => setActive(idx)}
              className={`px-2.5 py-1 rounded-lg text-[11px] font-semibold transition cursor-pointer ${
                on
                  ? 'bg-azure text-white'
                  : 'text-muted hover:text-ink hover:bg-paper'
              }`}
            >
              {title}
            </button>
          );
        })}
      </div>
      {current && <NodeRenderer nodeId={current.child} ctx={ctx} visited={visited} />}
    </div>
  );
}

function ModalNode({
  node,
  ctx,
  visited,
}: {
  node: A2uiModalComponent;
  ctx: RenderCtx;
  visited: Set<string>;
}) {
  const [open, setOpen] = useState(false);
  const triggerId = node.entryPointChild ?? node.trigger;
  const contentId = node.contentChild ?? node.content;

  return (
    <>
      <div onClick={() => setOpen(true)} className="inline-block cursor-pointer">
        {triggerId ? (
          <NodeRenderer nodeId={triggerId} ctx={ctx} visited={visited} />
        ) : (
          <button
            type="button"
            className="px-2.5 py-1 rounded-lg border border-line bg-card text-ink text-[11px] font-semibold"
          >
            Open
          </button>
        )}
      </div>
      {open && contentId && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/40 p-4"
          onClick={() => setOpen(false)}
        >
          <div
            className="w-full max-w-md rounded-2xl border border-line bg-sheet p-4 shadow-xl space-y-3"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex justify-end">
              <button
                type="button"
                onClick={() => setOpen(false)}
                className="p-1 rounded-lg text-muted hover:text-ink hover:bg-paper cursor-pointer"
                aria-label="Close modal"
              >
                <X className="w-4 h-4" />
              </button>
            </div>
            <NodeRenderer nodeId={contentId} ctx={ctx} visited={visited} />
          </div>
        </div>
      )}
    </>
  );
}

function ButtonNode({
  node,
  ctx,
  visited,
}: {
  node: A2uiButtonComponent;
  ctx: RenderCtx;
  visited: Set<string>;
}) {
  const busy = ctx.busyId === node.id;
  const label = node.label ? asString(resolveDynamicValue(node.label, ctx.dataModel)) : undefined;
  const variant = node.variant ?? 'default';

  const variantCls =
    variant === 'primary'
      ? 'bg-azure text-white border-azure hover:opacity-95'
      : variant === 'borderless'
        ? 'bg-transparent text-azure border-transparent hover:bg-azure-soft/60'
        : 'bg-paper text-ink border-line hover:border-azure-line hover:bg-azure-soft/50';

  return (
    <button
      type="button"
      disabled={busy}
      onClick={() => ctx.dispatchAction(node.id, node.action, 'click')}
      className={`inline-flex items-center justify-center gap-1.5 px-3 py-1.5 rounded-lg border text-[11px] font-semibold transition cursor-pointer disabled:opacity-50 ${variantCls}`}
    >
      {node.child ? (
        <NodeRenderer nodeId={node.child} ctx={ctx} visited={visited} />
      ) : (
        <span>{busy ? 'Working…' : label || 'Action'}</span>
      )}
    </button>
  );
}

function TextFieldNode({ node, ctx }: { node: A2uiTextFieldComponent; ctx: RenderCtx }) {
  const binding = node.value ?? node.text;
  const path = getBindingPath(binding);
  const resolved = asString(resolveDynamicValue(binding, ctx.dataModel));
  const [fallback, setFallback] = useState(resolved);
  const value = path ? resolved : fallback;

  const label = node.label ? asString(resolveDynamicValue(node.label, ctx.dataModel)) : '';
  const placeholder = node.placeholder
    ? asString(resolveDynamicValue(node.placeholder, ctx.dataModel))
    : '';

  const onChange = (next: string) => {
    if (path) ctx.setLocalVal(path, next);
    else setFallback(next);
  };

  const inputCls =
    'w-full rounded-lg border border-line bg-paper px-2.5 py-1.5 text-xs text-ink placeholder:text-faint focus:outline-none focus:border-azure';

  return (
    <label className="block space-y-1">
      {label && <span className="block text-[11px] font-medium text-muted">{label}</span>}
      {node.variant === 'longText' ? (
        <textarea
          rows={3}
          value={value}
          placeholder={placeholder}
          onChange={(e) => onChange(e.target.value)}
          className={inputCls}
        />
      ) : (
        <input
          type={
            node.variant === 'obscured'
              ? 'password'
              : node.variant === 'number'
                ? 'number'
                : 'text'
          }
          value={value}
          placeholder={placeholder}
          onChange={(e) => onChange(e.target.value)}
          className={inputCls}
        />
      )}
    </label>
  );
}

function CheckBoxNode({ node, ctx }: { node: A2uiCheckBoxComponent; ctx: RenderCtx }) {
  const path = getBindingPath(node.value);
  const resolved = asBoolean(resolveDynamicValue(node.value, ctx.dataModel));
  const [fallback, setFallback] = useState(resolved);
  const checked = path ? resolved : fallback;
  const label = asString(resolveDynamicValue(node.label, ctx.dataModel));

  const toggle = (next: boolean) => {
    if (path) ctx.setLocalVal(path, next);
    else setFallback(next);
  };

  return (
    <label className="inline-flex items-center gap-2 text-xs text-ink cursor-pointer select-none">
      <input
        type="checkbox"
        checked={checked}
        onChange={(e) => toggle(e.target.checked)}
        className="w-3.5 h-3.5 accent-azure rounded border-line"
      />
      <span>{label}</span>
    </label>
  );
}

function ChoicePickerNode({ node, ctx }: { node: A2uiChoicePickerComponent; ctx: RenderCtx }) {
  const path = getBindingPath(node.value);
  const rawVal = resolveDynamicValue(node.value, ctx.dataModel);
  const isMulti = node.variant === 'multipleSelection';

  const normalizeSelected = (v: unknown): string[] => {
    if (Array.isArray(v)) return v.map((x) => asString(x));
    if (typeof v === 'string' && v.length > 0) return [v];
    return [];
  };

  const [fallback, setFallback] = useState<string[]>(() => normalizeSelected(rawVal));
  const selected = path ? normalizeSelected(rawVal) : fallback;
  const label = node.label ? asString(resolveDynamicValue(node.label, ctx.dataModel)) : '';

  const update = (next: string[]) => {
    const out = isMulti ? next : next[0] ?? '';
    if (path) ctx.setLocalVal(path, out);
    else setFallback(next);
  };

  const toggleOption = (optVal: string) => {
    if (!isMulti) {
      update([optVal]);
      return;
    }
    const exists = selected.includes(optVal);
    update(exists ? selected.filter((v) => v !== optVal) : [...selected, optVal]);
  };

  const isChips = node.displayStyle === 'chips' || !isMulti;

  return (
    <div className="space-y-1.5">
      {label && <p className="text-[11px] font-medium text-muted">{label}</p>}
      <div className={isChips ? 'flex flex-wrap gap-1.5' : 'space-y-1'}>
        {node.options.map((opt) => {
          const optLabel = asString(resolveDynamicValue(opt.label, ctx.dataModel), opt.value);
          const on = selected.includes(opt.value);
          if (isChips) {
            return (
              <button
                key={opt.value}
                type="button"
                onClick={() => toggleOption(opt.value)}
                className={`px-2.5 py-1 rounded-lg border text-[11px] font-medium transition cursor-pointer ${
                  on
                    ? 'bg-azure text-white border-azure'
                    : 'bg-paper text-ink border-line hover:border-azure-line hover:bg-azure-soft/50'
                }`}
              >
                {optLabel}
              </button>
            );
          }
          return (
            <label
              key={opt.value}
              className="flex items-center gap-2 rounded-lg border border-line bg-paper px-2.5 py-1.5 text-xs text-ink cursor-pointer"
            >
              <input
                type={isMulti ? 'checkbox' : 'radio'}
                checked={on}
                onChange={() => toggleOption(opt.value)}
                className="accent-azure"
              />
              <span>{optLabel}</span>
            </label>
          );
        })}
      </div>
    </div>
  );
}

function DateTimeNode({ node, ctx }: { node: A2uiDateTimeInputComponent; ctx: RenderCtx }) {
  const path = getBindingPath(node.value);
  const resolved = asString(resolveDynamicValue(node.value, ctx.dataModel));
  const [fallback, setFallback] = useState(resolved);
  const value = path ? resolved : fallback;
  const label = node.label ? asString(resolveDynamicValue(node.label, ctx.dataModel)) : '';

  const enableDate = node.enableDate ?? true;
  const enableTime = node.enableTime ?? false;
  const type = enableDate && enableTime ? 'datetime-local' : enableTime ? 'time' : 'date';

  const onChange = (next: string) => {
    if (path) ctx.setLocalVal(path, next);
    else setFallback(next);
  };

  return (
    <label className="block space-y-1">
      {label && <span className="block text-[11px] font-medium text-muted">{label}</span>}
      <input
        type={type}
        value={value}
        min={node.min}
        max={node.max}
        onChange={(e) => onChange(e.target.value)}
        className="w-full rounded-lg border border-line bg-paper px-2.5 py-1.5 text-xs text-ink focus:outline-none focus:border-azure"
      />
    </label>
  );
}

function SliderNode({ node, ctx }: { node: A2uiSliderComponent; ctx: RenderCtx }) {
  const path = getBindingPath(node.value);
  const min = node.min ?? 0;
  const max = node.max ?? 100;
  const step = node.step ?? 1;
  const resolved = asNumber(resolveDynamicValue(node.value, ctx.dataModel), min);
  const [fallback, setFallback] = useState(resolved);
  const value = path ? resolved : fallback;
  const label = node.label ? asString(resolveDynamicValue(node.label, ctx.dataModel)) : '';

  const onChange = (next: number) => {
    if (path) ctx.setLocalVal(path, next);
    else setFallback(next);
  };

  return (
    <label className="block space-y-1">
      <div className="flex items-center justify-between text-[11px] text-muted">
        <span>{label}</span>
        <span className="font-mono font-semibold text-ink">{value}</span>
      </div>
      <input
        type="range"
        min={min}
        max={max}
        step={step}
        value={value}
        onChange={(e) => onChange(Number(e.target.value))}
        className="w-full accent-azure"
      />
    </label>
  );
}

/* ── Relie Custom Catalog Components ───────────────────────────────────────── */

function FileLinkNode({ node, ctx }: { node: RelieFileLinkComponent; ctx: RenderCtx }) {
  const filePath = asString(resolveDynamicValue(node.path, ctx.dataModel));
  const label = asString(resolveDynamicValue(node.label, ctx.dataModel)) || filePath;
  if (!filePath) return null;

  const handleOpen = () => {
    if (ctx.onOpenFile) {
      ctx.onOpenFile(filePath, node.line);
      return;
    }
    if (typeof window !== 'undefined') {
      window.dispatchEvent(
        new CustomEvent('relie:open-file', { detail: { path: filePath, line: node.line } }),
      );
    }
  };

  return (
    <button
      type="button"
      onClick={handleOpen}
      title={node.line ? `${filePath}:${node.line}` : filePath}
      className="inline-flex items-center gap-1.5 rounded-lg border border-azure-line bg-azure-soft/60 px-2 py-1 text-[11px] font-mono text-azure hover:bg-azure-soft transition cursor-pointer max-w-full"
    >
      <FileCode className="w-3.5 h-3.5 shrink-0" />
      <span className="truncate">
        {label}
        {node.line ? `:${node.line}` : ''}
      </span>
    </button>
  );
}

function GoalBadgeNode({ node, ctx }: { node: RelieGoalBadgeComponent; ctx: RenderCtx }) {
  const goalId = asNumber(resolveDynamicValue(node.goalId, ctx.dataModel), 0);
  const title = asString(resolveDynamicValue(node.title, ctx.dataModel));
  const status = asString(resolveDynamicValue(node.status, ctx.dataModel), 'open').toLowerCase();
  const project = asString(resolveDynamicValue(node.project, ctx.dataModel));

  const toneCls =
    status === 'done'
      ? 'border-ok-line bg-ok-soft text-emerald-800 dark:text-emerald-300'
      : status === 'working' || status === 'running'
        ? 'border-apricot-line bg-apricot-soft text-apricot'
        : status === 'blocked'
          ? 'border-red-300 bg-red-50 text-red-700 dark:border-red-900 dark:bg-red-950/40 dark:text-red-300'
          : 'border-azure-line bg-azure-soft/60 text-azure';

  const handleClick = () => {
    if (!goalId) return;
    if (ctx.onFocusGoal) {
      ctx.onFocusGoal(goalId);
      return;
    }
    if (typeof window !== 'undefined') {
      window.dispatchEvent(new CustomEvent('relie:focus-goal', { detail: { goalId } }));
    }
  };

  return (
    <button
      type="button"
      onClick={handleClick}
      className={`inline-flex items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-[11px] font-medium transition cursor-pointer hover:opacity-90 ${toneCls}`}
    >
      <Target className="w-3 h-3 shrink-0" />
      <span className="font-mono font-bold">#{goalId}</span>
      {title && <span className="truncate max-w-48">{title}</span>}
      {project && <span className="text-[10px] opacity-75">· {project}</span>}
    </button>
  );
}

function DiffSnippetNode({ node, ctx }: { node: RelieDiffSnippetComponent; ctx: RenderCtx }) {
  const diff = asString(resolveDynamicValue(node.diff, ctx.dataModel));
  const path = node.path ? asString(resolveDynamicValue(node.path, ctx.dataModel)) : '';
  const title = node.title ? asString(resolveDynamicValue(node.title, ctx.dataModel)) : '';
  if (!diff) return null;

  const lines = diff.split('\n');
  const capped = node.maxLines && lines.length > node.maxLines ? lines.slice(0, node.maxLines) : lines;

  return (
    <div className="rounded-xl border border-line bg-paper overflow-hidden">
      {(path || title) && (
        <div className="flex items-center justify-between border-b border-line bg-card px-2.5 py-1 text-[10px] font-mono text-muted">
          <span className="truncate">{title || path}</span>
          {title && path && <span className="truncate opacity-75 ml-2">{path}</span>}
        </div>
      )}
      <pre className="p-2 font-mono text-[11px] leading-snug overflow-x-auto max-h-56 overflow-y-auto">
        {capped.map((line, i) => {
          const cls = line.startsWith('+')
            ? 'text-emerald-700 dark:text-emerald-400 bg-emerald-500/10'
            : line.startsWith('-')
              ? 'text-red-700 dark:text-red-400 bg-red-500/10'
              : line.startsWith('@@')
                ? 'text-azure'
                : 'text-ink';
          return (
            <div key={i} className={`px-1 rounded-xs whitespace-pre ${cls}`}>
              {line || ' '}
            </div>
          );
        })}
      </pre>
    </div>
  );
}

function ApprovalBarNode({ node, ctx }: { node: RelieApprovalBarComponent; ctx: RenderCtx }) {
  const title = node.title ? asString(resolveDynamicValue(node.title, ctx.dataModel)) : '';
  const approvalId = node.approvalId
    ? asString(resolveDynamicValue(node.approvalId, ctx.dataModel))
    : undefined;
  const allowLabel = asString(resolveDynamicValue(node.allowLabel, ctx.dataModel), 'Allow');
  const denyLabel = asString(resolveDynamicValue(node.denyLabel, ctx.dataModel), 'Deny');
  const askLabel = asString(resolveDynamicValue(node.askLabel, ctx.dataModel), 'Ask');
  const status = node.status ? asString(resolveDynamicValue(node.status, ctx.dataModel)) : '';
  const busy = ctx.busyId === node.id;

  const btn =
    'cursor-pointer inline-flex items-center gap-1 px-2.5 py-1 rounded-lg border text-[11px] font-semibold transition disabled:opacity-50';

  return (
    <div className="rounded-xl border border-amber-300 dark:border-amber-800 bg-amber-50 dark:bg-amber-950/40 p-2.5 space-y-2">
      {title && (
        <div className="flex items-center gap-1.5 font-semibold text-amber-900 dark:text-amber-200 text-xs">
          <ShieldQuestion className="w-3.5 h-3.5 text-amber-600 dark:text-amber-400 shrink-0" />
          <span>{title}</span>
        </div>
      )}
      {status ? (
        <span className="inline-flex items-center gap-1 text-[11px] font-medium text-muted">
          <Check className="w-3 h-3 text-emerald-600" /> {status}
        </span>
      ) : (
        <div className="flex flex-wrap items-center gap-1.5">
          <button
            type="button"
            disabled={busy}
            onClick={() =>
              ctx.dispatchAction(node.id, undefined, node.allowAction || 'approve', {
                decision: 'allow',
                ...(approvalId ? { approvalId } : {}),
              })
            }
            className={`${btn} bg-emerald-600 text-white border-emerald-600`}
          >
            <Check className="w-3 h-3" /> {allowLabel}
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={() =>
              ctx.dispatchAction(node.id, undefined, node.denyAction || 'deny', {
                decision: 'deny',
                ...(approvalId ? { approvalId } : {}),
              })
            }
            className={`${btn} bg-paper text-red-700 dark:text-red-400 border-red-200 dark:border-red-900`}
          >
            <X className="w-3 h-3" /> {denyLabel}
          </button>
          {node.showAsk && (
            <button
              type="button"
              disabled={busy}
              onClick={() =>
                ctx.dispatchAction(node.id, undefined, node.askAction || 'ask', {
                  decision: 'ask',
                  ...(approvalId ? { approvalId } : {}),
                })
              }
              className={`${btn} bg-paper text-azure border-azure-line`}
            >
              {askLabel}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
