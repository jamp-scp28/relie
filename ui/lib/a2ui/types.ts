// A2UI v0.9 protocol types (subset Relie renders).
// Spec: https://a2ui.org — agent → client messages are one-key envelopes carrying
// `"version": "v0.9"`; the UI is a flat adjacency list of components keyed by id,
// bound to a per-surface JSON data model through JSON Pointers.

export const A2UI_VERSION = 'v0.9' as const;
export type A2uiVersion = typeof A2UI_VERSION;

/** The id every surface's tree starts from. */
export const ROOT_COMPONENT_ID = 'root';

/** Catalog id of A2UI's basic catalog; Relie's own catalog extends it. */
export const BASIC_CATALOG_ID = 'https://a2ui.org/specification/v0_9/basic_catalog.json';
export const RELIE_CATALOG_ID = 'relie:catalog/v1';

export type JsonPrimitive = string | number | boolean | null;
export type JsonValue = JsonPrimitive | JsonValue[] | { [key: string]: JsonValue };
export type JsonObject = { [key: string]: JsonValue };

// ── Dynamic values ────────────────────────────────────────────────────────────

/** A value read from the data model. Absolute (`/a/b`) or relative to the current
 *  template item scope (`name`). */
export interface DataBinding {
  path: string;
}

/** A client-side function call (e.g. `formatDate`, `required`). Unknown calls resolve to undefined. */
export interface FunctionCall {
  call: string;
  args?: Record<string, DynamicValue>;
  returnType?: 'string' | 'number' | 'boolean' | 'array' | 'object' | 'any' | 'void';
}

export type DynamicValue<T extends JsonValue = JsonValue> = T | DataBinding | FunctionCall;
export type DynamicString = DynamicValue<string>;
export type DynamicNumber = DynamicValue<number>;
export type DynamicBoolean = DynamicValue<boolean>;

// ── Children ─────────────────────────────────────────────────────────────────

/** Repeat `componentId` once per item of the array/object at `path`. */
export interface ChildTemplate {
  path: string;
  componentId: string;
}

export type ChildList = string[] | ChildTemplate;

// ── Actions & checks ─────────────────────────────────────────────────────────

export interface EventAction {
  event: {
    name: string;
    /** Values resolved against the data model when the action fires. */
    context?: Record<string, DynamicValue>;
  };
}

export interface LocalFunctionAction {
  functionCall: FunctionCall;
}

export type Action = EventAction | LocalFunctionAction;

export interface CheckRule {
  condition: DynamicBoolean;
  message: string;
}

// ── Components ───────────────────────────────────────────────────────────────

interface ComponentBase {
  id: string;
  /** Flex weight inside a Row/Column. */
  weight?: number;
  accessibility?: { label?: DynamicString; description?: DynamicString };
}

export interface TextComponent extends ComponentBase {
  component: 'Text';
  text: DynamicString;
  variant?: 'h1' | 'h2' | 'h3' | 'h4' | 'h5' | 'caption' | 'body';
}
export interface ImageComponent extends ComponentBase {
  component: 'Image';
  url: DynamicString;
  fit?: 'contain' | 'cover' | 'fill' | 'none' | 'scale-down';
  variant?: 'icon' | 'avatar' | 'smallFeature' | 'mediumFeature' | 'largeFeature' | 'header';
}
export interface IconComponent extends ComponentBase {
  component: 'Icon';
  name: DynamicString;
}
export interface VideoComponent extends ComponentBase {
  component: 'Video';
  url: DynamicString;
}
export interface AudioPlayerComponent extends ComponentBase {
  component: 'AudioPlayer';
  url: DynamicString;
  description?: DynamicString;
}
export interface DividerComponent extends ComponentBase {
  component: 'Divider';
  axis?: 'horizontal' | 'vertical';
}

type Justify = 'start' | 'center' | 'end' | 'spaceBetween' | 'spaceAround' | 'spaceEvenly' | 'stretch';
type Align = 'start' | 'center' | 'end' | 'stretch';

export interface RowComponent extends ComponentBase {
  component: 'Row';
  children: ChildList;
  justify?: Justify;
  align?: Align;
}
export interface ColumnComponent extends ComponentBase {
  component: 'Column';
  children: ChildList;
  justify?: Justify;
  align?: Align;
}
export interface ListComponent extends ComponentBase {
  component: 'List';
  children: ChildList;
  direction?: 'vertical' | 'horizontal';
  align?: Align;
}
export interface CardComponent extends ComponentBase {
  component: 'Card';
  child: string;
}
export interface TabsComponent extends ComponentBase {
  component: 'Tabs';
  tabs: { title: DynamicString; child: string }[];
}
export interface ModalComponent extends ComponentBase {
  component: 'Modal';
  trigger: string;
  content: string;
}

export interface ButtonComponent extends ComponentBase {
  component: 'Button';
  child: string;
  action: Action;
  variant?: 'default' | 'primary' | 'borderless';
  checks?: CheckRule[];
}
export interface TextFieldComponent extends ComponentBase {
  component: 'TextField';
  label: DynamicString;
  /** Two-way bound: a DataBinding is written back on edit. */
  value?: DynamicString;
  variant?: 'shortText' | 'longText' | 'number' | 'obscured';
  validationRegexp?: string;
  checks?: CheckRule[];
}
export interface CheckBoxComponent extends ComponentBase {
  component: 'CheckBox';
  label: DynamicString;
  value: DynamicBoolean;
  checks?: CheckRule[];
}
export interface ChoicePickerComponent extends ComponentBase {
  component: 'ChoicePicker';
  label?: DynamicString;
  options: { label: DynamicString; value: string }[];
  /** Selected option values (string[]); two-way bound. */
  value: DynamicValue<string[]>;
  variant?: 'mutuallyExclusive' | 'multipleSelection';
  displayStyle?: 'checkbox' | 'chips';
  checks?: CheckRule[];
}
export interface DateTimeInputComponent extends ComponentBase {
  component: 'DateTimeInput';
  label?: DynamicString;
  value: DynamicString;
  enableDate?: boolean;
  enableTime?: boolean;
  min?: DynamicString;
  max?: DynamicString;
  checks?: CheckRule[];
}
export interface SliderComponent extends ComponentBase {
  component: 'Slider';
  label?: DynamicString;
  value: DynamicNumber;
  min?: number;
  max: number;
  checks?: CheckRule[];
}

// Relie catalog extensions.
export interface FileLinkComponent extends ComponentBase {
  component: 'FileLink';
  path: DynamicString;
  label?: DynamicString;
  line?: DynamicNumber;
}
export interface GoalBadgeComponent extends ComponentBase {
  component: 'GoalBadge';
  goalId: DynamicNumber;
  label?: DynamicString;
}
export interface DiffSnippetComponent extends ComponentBase {
  component: 'DiffSnippet';
  diff: DynamicString;
  path?: DynamicString;
}
export interface ApprovalBarComponent extends ComponentBase {
  component: 'ApprovalBar';
  prompt?: DynamicString;
  /** Fired with context `{ decision: 'allow' | 'deny' | 'ask' }` merged in. */
  action: EventAction;
  allowAsk?: boolean;
}

export type BasicComponent =
  | TextComponent
  | ImageComponent
  | IconComponent
  | VideoComponent
  | AudioPlayerComponent
  | DividerComponent
  | RowComponent
  | ColumnComponent
  | ListComponent
  | CardComponent
  | TabsComponent
  | ModalComponent
  | ButtonComponent
  | TextFieldComponent
  | CheckBoxComponent
  | ChoicePickerComponent
  | DateTimeInputComponent
  | SliderComponent;

export type RelieComponent = FileLinkComponent | GoalBadgeComponent | DiffSnippetComponent | ApprovalBarComponent;

export type KnownComponent = BasicComponent | RelieComponent;
export type ComponentType = KnownComponent['component'];

/** What actually arrives on the wire: a known shape, or anything with id + component
 *  (an unknown type is kept and rendered as a fallback, never executed). */
export type AnyComponent = KnownComponent | (ComponentBase & { component: string; [prop: string]: unknown });

export const BASIC_COMPONENT_TYPES: readonly BasicComponent['component'][] = [
  'Text', 'Image', 'Icon', 'Video', 'AudioPlayer', 'Divider',
  'Row', 'Column', 'List', 'Card', 'Tabs', 'Modal',
  'Button', 'TextField', 'CheckBox', 'ChoicePicker', 'DateTimeInput', 'Slider',
];
export const RELIE_COMPONENT_TYPES: readonly RelieComponent['component'][] = [
  'FileLink', 'GoalBadge', 'DiffSnippet', 'ApprovalBar',
];

// ── Server → client messages ─────────────────────────────────────────────────

export interface Theme {
  primaryColor?: string;
  iconUrl?: string;
  agentDisplayName?: string;
}

export interface CreateSurfaceMessage {
  version: A2uiVersion;
  createSurface: {
    surfaceId: string;
    catalogId: string;
    theme?: Theme;
    /** When true, the client attaches the full data model to every action it sends. */
    sendDataModel?: boolean;
  };
}

export interface UpdateComponentsMessage {
  version: A2uiVersion;
  updateComponents: {
    surfaceId: string;
    components: AnyComponent[];
  };
}

export interface UpdateDataModelMessage {
  version: A2uiVersion;
  updateDataModel: {
    surfaceId: string;
    /** JSON Pointer; omitted or "/" = whole model. */
    path?: string;
    /** Omitted = remove the value at `path`. */
    value?: JsonValue;
  };
}

export interface DeleteSurfaceMessage {
  version: A2uiVersion;
  deleteSurface: { surfaceId: string };
}

export type ServerMessage =
  | CreateSurfaceMessage
  | UpdateComponentsMessage
  | UpdateDataModelMessage
  | DeleteSurfaceMessage;

export type ServerMessageKind = 'createSurface' | 'updateComponents' | 'updateDataModel' | 'deleteSurface';

// ── Client → server messages ─────────────────────────────────────────────────

export interface ActionMessage {
  version: A2uiVersion;
  action: {
    name: string;
    surfaceId: string;
    sourceComponentId: string;
    /** ISO-8601. */
    timestamp: string;
    context: JsonObject;
  };
  /** Present when the surface was created with `sendDataModel: true`. */
  dataModel?: JsonValue;
}

export interface ClientErrorMessage {
  version: A2uiVersion;
  error: {
    code: 'VALIDATION_FAILED' | string;
    surfaceId: string;
    path?: string;
    message: string;
  };
}

export type ClientMessage = ActionMessage | ClientErrorMessage;

// ── Type guards ──────────────────────────────────────────────────────────────

const isObj = (v: unknown): v is Record<string, unknown> => typeof v === 'object' && v !== null && !Array.isArray(v);

export function isDataBinding(v: unknown): v is DataBinding {
  return isObj(v) && typeof v.path === 'string' && Object.keys(v).length === 1;
}

export function isFunctionCall(v: unknown): v is FunctionCall {
  return isObj(v) && typeof v.call === 'string';
}

export function isChildTemplate(v: unknown): v is ChildTemplate {
  return isObj(v) && typeof v.path === 'string' && typeof v.componentId === 'string';
}

export function isEventAction(v: unknown): v is EventAction {
  return isObj(v) && isObj(v.event) && typeof v.event.name === 'string';
}

export function isKnownComponentType(t: string): t is ComponentType {
  return (BASIC_COMPONENT_TYPES as readonly string[]).includes(t) || (RELIE_COMPONENT_TYPES as readonly string[]).includes(t);
}
