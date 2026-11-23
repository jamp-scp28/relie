// Run: node --experimental-strip-types --no-warnings lib/a2ui/a2ui.check.ts
import assert from 'node:assert/strict';
import { register } from 'node:module';

// The library uses extensionless imports (Next/tsc style); teach Node to try ".ts".
register(
  'data:text/javascript,' +
    encodeURIComponent(`export async function resolve(s, c, next) {
      try { return await next(s, c); } catch (e) {
        if (s.startsWith('.') && !/\\.[cm]?[jt]s$/.test(s)) return next(s + '.ts', c);
        throw e;
      }
    }`),
);

const P = await import('./pointer.ts');
const R = await import('./reducer.ts');
const S = await import('./sse.ts');
type SurfacesState = import('./reducer.ts').SurfacesState;
type ServerMessage = import('./types.ts').ServerMessage;
type EventAction = import('./types.ts').EventAction;

const { extractSurfaceMessage } = S;

const { getPointer, setPointer, removePointer, parsePointer, formatPointer, resolvePath, PointerError } = P;
const {
  EMPTY_SURFACES, parseServerMessage, parseJsonl, reduceSurfaces, reduceAll, writeBinding,
  resolveDynamic, resolveString, resolveChildren, reachableIds, isRenderable, buildActionMessage,
  failedChecks, bindingPath,
} = R;

// ── pointer ──
assert.deepEqual(parsePointer('/a~1b/c~0d/0'), ['a/b', 'c~d', '0']);
assert.deepEqual(parsePointer('/'), []);
assert.equal(formatPointer(['a/b', 'c~d', 0]), '/a~1b/c~0d/0');
assert.throws(() => parsePointer('nope'), PointerError);
const doc = { form: { email: 'a@b.c', tags: ['x', 'y'] } };
assert.equal(getPointer(doc, '/form/email'), 'a@b.c');
assert.equal(getPointer(doc, '/form/tags/1'), 'y');
assert.equal(getPointer(doc, '/form/missing/deep'), undefined);
assert.equal(getPointer(doc, '/form/tags/01'), undefined);
assert.deepEqual(getPointer(doc, '/'), doc);
const d2 = setPointer(doc, '/form/name', 'Ana') as { form: { name: string; tags: string[] } };
assert.equal(d2.form.name, 'Ana');
assert.equal((doc.form as Record<string, unknown>).name, undefined, 'set is immutable');
assert.equal(d2.form.tags, doc.form.tags, 'untouched branches are shared');
assert.deepEqual(getPointer(setPointer(doc, '/form/tags/-', 'z'), '/form/tags'), ['x', 'y', 'z']);
assert.deepEqual(setPointer({}, '/a/b/c', 1), { a: { b: { c: 1 } } });
assert.deepEqual(setPointer([], '/2', 'q'), [null, null, 'q']);
assert.throws(() => setPointer({}, '/__proto__/x', 1), PointerError);
assert.deepEqual(removePointer(doc, '/form/tags/0'), { form: { email: 'a@b.c', tags: ['y'] } });
assert.deepEqual(removePointer(doc, '/form/email'), { form: { tags: ['x', 'y'] } });
assert.equal(removePointer(doc, '/nope/x'), doc, 'missing path returns same ref');
assert.equal(resolvePath('/abs', '/items/0'), '/abs');
assert.equal(resolvePath('title', '/items/0'), '/items/0/title');
assert.equal(resolvePath('title'), '/title');

// ── parsing ──
assert.equal(parseServerMessage({ version: 'v0.8', createSurface: { surfaceId: 's', catalogId: 'c' } }).ok, false);
assert.equal(parseServerMessage({ version: 'v0.9', createSurface: { surfaceId: 's' } }).ok, false);
assert.equal(
  parseServerMessage({ version: 'v0.9', createSurface: { surfaceId: 's', catalogId: 'c' }, deleteSurface: { surfaceId: 's' } }).ok,
  false,
);
assert.equal(parseServerMessage('{bad').ok, false);
assert.equal(parseServerMessage({ version: 'v0.9', updateComponents: { surfaceId: 's', components: [{ id: 'x' }] } }).ok, false);
assert.equal(parseServerMessage({ version: 'v0.9', updateDataModel: { surfaceId: 's', path: 'rel' } }).ok, false);

const stream = [
  { version: 'v0.9', createSurface: { surfaceId: 'pick', catalogId: 'relie:catalog/v1', sendDataModel: true } },
  {
    version: 'v0.9',
    updateComponents: {
      surfaceId: 'pick',
      components: [
        { id: 'root', component: 'Column', children: ['title', 'list', 'email', 'go'] },
        { id: 'title', component: 'Text', text: { path: '/title' }, variant: 'h3' },
        { id: 'list', component: 'List', children: { path: '/tickets', componentId: 'row' } },
        { id: 'row', component: 'Text', text: { path: 'key' } },
        {
          id: 'email', component: 'TextField', label: 'Email', value: { path: '/form/email' },
          checks: [{ condition: { call: 'required', args: { value: { path: '/form/email' } } }, message: 'Email required' }],
        },
        { id: 'go_label', component: 'Text', text: 'Start' },
        {
          id: 'go', component: 'Button', child: 'go_label', variant: 'primary',
          action: { event: { name: 'start_ticket', context: { email: { path: '/form/email' }, title: { path: '/title' } } } },
        },
      ],
    },
  },
  { version: 'v0.9', updateDataModel: { surfaceId: 'pick', value: { title: 'Pick a ticket', tickets: [{ key: 'RH-1' }, { key: 'RH-2' }] } } },
];
const parsed = parseJsonl(stream.map((m) => JSON.stringify(m)).join('\n') + '\n\n');
assert.equal(parsed.length, 3);
assert.ok(parsed.every((p) => p.ok));
const msgs = parsed.map((p) => (p.ok ? p.message : null)) as ServerMessage[];

// ── reducer ──
let s: SurfacesState = reduceAll(EMPTY_SURFACES, msgs);
const pick = s.pick;
assert.ok(isRenderable(pick));
assert.equal(pick.revision, 3);
assert.equal(resolveString({ path: '/title' }, pick.dataModel), 'Pick a ticket');
const rows = resolveChildren((pick.components.list as { children: never }).children, pick.dataModel);
assert.deepEqual(rows.map((r) => r.scope), ['/tickets/0', '/tickets/1']);
assert.equal(resolveString({ path: 'key' }, pick.dataModel, rows[1].scope), 'RH-2');
assert.deepEqual([...reachableIds(pick)].sort(), ['email', 'go', 'go_label', 'list', 'root', 'row', 'title']);

// unknown surface → no-op, same ref
assert.equal(reduceSurfaces(s, { version: 'v0.9', updateDataModel: { surfaceId: 'nope', path: '/x', value: 1 } }), s);

// checks + two-way binding
const emailChecks = (pick.components.email as unknown as { checks: { condition: never; message: string }[] }).checks;
assert.deepEqual(failedChecks(emailChecks, pick.dataModel), ['Email required']);
assert.equal(bindingPath({ path: '/form/email' }), '/form/email');
assert.equal(bindingPath('literal'), undefined);
s = writeBinding(s, 'pick', '/form/email', 'ana@x.co');
assert.deepEqual(failedChecks(emailChecks, s.pick.dataModel), []);
assert.equal((s.pick.dataModel as { tickets: unknown }).tickets, (pick.dataModel as { tickets: unknown }).tickets);

// action message
const goAction = (s.pick.components.go as unknown as { action: EventAction }).action;
const act = buildActionMessage(s.pick, 'go', goAction, '/', {}, new Date('2026-11-23T00:00:00Z'));
assert.deepEqual(act.action, {
  name: 'start_ticket',
  surfaceId: 'pick',
  sourceComponentId: 'go',
  timestamp: '2026-11-23T00:00:00.000Z',
  context: { email: 'ana@x.co', title: 'Pick a ticket' },
});
assert.ok(act.dataModel, 'sendDataModel attaches model');

// component upsert, partial data removal, surface delete
s = reduceSurfaces(s, {
  version: 'v0.9',
  updateComponents: { surfaceId: 'pick', components: [{ id: 'title', component: 'Text', text: 'Renamed' }] },
});
assert.equal(resolveString((s.pick.components.title as { text: string }).text, s.pick.dataModel), 'Renamed');
s = reduceSurfaces(s, { version: 'v0.9', updateDataModel: { surfaceId: 'pick', path: '/tickets/0' } });
assert.deepEqual(getPointer(s.pick.dataModel, '/tickets'), [{ key: 'RH-2' }]);
s = reduceSurfaces(s, { version: 'v0.9', deleteSurface: { surfaceId: 'pick' } });
assert.equal(s.pick, undefined);

// function calls
assert.equal(resolveDynamic({ call: 'regex', args: { value: 'RH-12', pattern: '^RH-\\d+$' } }, {}), true);
assert.equal(resolveDynamic({ call: 'and', args: { values: [true, { call: 'not', args: { value: false } }] } }, {}), true);
assert.equal(resolveDynamic({ call: 'unknownFn' }, {}), undefined);
assert.equal(resolveDynamic({ call: 'toString' }, {}), undefined, 'no prototype lookup');

// cycle guard
const cyc = reduceAll(EMPTY_SURFACES, [
  { version: 'v0.9', createSurface: { surfaceId: 'c', catalogId: 'x' } },
  {
    version: 'v0.9',
    updateComponents: {
      surfaceId: 'c',
      components: [
        { id: 'root', component: 'Card', child: 'a' },
        { id: 'a', component: 'Column', children: ['root'] },
      ],
    },
  },
]);
assert.deepEqual([...reachableIds(cyc.c)].sort(), ['a', 'root']);

// SSE surface event extraction
assert.equal(extractSurfaceMessage(null, 's1'), null);
assert.equal(extractSurfaceMessage({ type: 'queue', session: 's1', queue: [] }, 's1'), null);
assert.equal(
  extractSurfaceMessage({ type: 'surface', session: 's2', message: { version: 'v0.9', createSurface: { surfaceId: 'x', catalogId: 'c' } } }, 's1'),
  null,
);
assert.deepEqual(
  extractSurfaceMessage({ type: 'surface', session: 's1', message: { version: 'v0.9', createSurface: { surfaceId: 'x', catalogId: 'c' } } }, 's1'),
  { version: 'v0.9', createSurface: { surfaceId: 'x', catalogId: 'c' } },
);
assert.deepEqual(
  extractSurfaceMessage({ type: 'a2ui', sessionId: 's1', payload: { version: 'v0.9', deleteSurface: { surfaceId: 'x' } } }, 's1'),
  { version: 'v0.9', deleteSurface: { surfaceId: 'x' } },
);
assert.deepEqual(
  extractSurfaceMessage({ type: 'surface', session: 's1', version: 'v0.9', updateDataModel: { surfaceId: 'x', path: '/k', value: 42 } }, 's1'),
  { type: 'surface', session: 's1', version: 'v0.9', updateDataModel: { surfaceId: 'x', path: '/k', value: 42 } },
);
assert.deepEqual(
  extractSurfaceMessage({ version: 'v0.9', createSurface: { surfaceId: 'x', catalogId: 'c' } }, 's1'),
  { version: 'v0.9', createSurface: { surfaceId: 'x', catalogId: 'c' } },
);

console.log('a2ui ok');
