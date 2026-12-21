'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const html = fs.readFileSync('board.html', 'utf8');
const script = html.match(/<script>([\s\S]*?)<\/script>/)?.[1];
assert.ok(script, 'served board includes its script');

// Verify dark & light CSS tokens and explicit Retry button height exist in served CSS.
assert.match(html, /--bg-card-queued:/);
assert.match(html, /--accent-card-queued:/);
assert.match(html, /--bg-card-completed:/);
assert.match(html, /\.task-card\.queued-card\s*\{[\s\S]*border-left:\s*3px solid var\(--accent-card-queued\)/);
assert.match(html, /\.task-card\.completed-card\s*\{[\s\S]*border-left:\s*3px solid var\(--swimlane-completed\)/);
assert.match(html, /\.btn-card-action\.btn-card-retry\s*\{[\s\S]*height:\s*28px;[\s\S]*white-space:\s*nowrap;/);

const elements = new Map();
function element(id) {
    if (!elements.has(id)) {
        elements.set(id, {
            innerHTML: '',
            textContent: '',
            style: {},
            value: '',
            checked: false,
            focus() { document.activeElement = this; },
            closest() { return null; },
            classList: { add() {}, remove() {}, contains() { return false; } },
        });
    }
    return elements.get(id);
}

const document = {
    activeElement: null,
    getElementById: element,
    addEventListener() {},
    documentElement: { removeAttribute() {}, setAttribute() {} },
};

const board = [
    // TODO lane: oldest, newest, tie-A, tie-B, missing timestamp, queued
    { code: 'T1', slug: 'todo-oldest', priority: 'HIGH', stage: 'PENDING', status: 'BACKLOG', created: '2026-12-01T00:00:00Z', last_updated: '2026-12-10T01:00:00Z', paused: true, queued: false },
    { code: 'T2', slug: 'todo-missing-ts', priority: 'HIGH', stage: 'PENDING', status: 'BACKLOG', created: '2026-12-01T00:00:00Z', paused: true, queued: false },
    { code: 'T3', slug: 'todo-tie-a', priority: 'HIGH', stage: 'PENDING', status: 'BACKLOG', created: '2026-12-01T00:00:00Z', last_updated: '2026-12-12T05:00:00Z', paused: true, queued: false },
    { code: 'T4', slug: 'todo-tie-b', priority: 'HIGH', stage: 'PENDING', status: 'BACKLOG', created: '2026-12-01T00:00:00Z', last_updated: '2026-12-12T05:00:00Z', paused: true, queued: true, queue_position: 1 },
    { code: 'T5', slug: 'todo-newest', priority: 'HIGH', stage: 'PENDING', status: 'BACKLOG', created: '2026-12-01T00:00:00Z', last_updated: '2026-12-15T09:00:00Z', paused: true, queued: true, queue_position: 2 },
    // IN_PROGRESS lane: paused/idle (newer) vs active slot-assigned (older) vs failed-with-retry (oldest)
    { code: 'T6', slug: 'progress-failed', priority: 'HIGH', stage: 'IN_PROGRESS', status: 'VERIFY_FAIL', created: '2026-12-01T00:00:00Z', last_updated: '2026-12-11T01:00:00Z', paused: true, queued: false },
    { code: 'T7', slug: 'progress-active-slot', priority: 'HIGH', stage: 'IN_PROGRESS', status: 'IMPLEMENT_IN_PROGRESS', created: '2026-12-01T00:00:00Z', last_updated: '2026-12-13T01:00:00Z', paused: false, pid: 9999, queued: false },
    { code: 'T8', slug: 'progress-idle-paused', priority: 'HIGH', stage: 'IN_PROGRESS', status: 'IMPLEMENT_IN_PROGRESS', created: '2026-12-01T00:00:00Z', last_updated: '2026-12-16T01:00:00Z', paused: true, queued: false },
    // COMPLETED lane: older then newer
    { code: 'T9', slug: 'done-older', priority: 'HIGH', stage: 'TASK_COMPLETED', status: 'TASK_COMPLETED', created: '2026-12-01T00:00:00Z', last_updated: '2026-12-11T00:00:00Z', paused: false, queued: false },
    { code: 'T10', slug: 'done-newer', priority: 'HIGH', stage: 'TASK_COMPLETED', status: 'TASK_COMPLETED', created: '2026-12-01T00:00:00Z', last_updated: '2026-12-16T08:00:00Z', paused: false, queued: false },
    { code: 'T11', slug: 'done-stale-paused-flag', priority: 'HIGH', stage: 'COMPLETED', status: 'TASK_COMPLETED', created: '2026-12-01T00:00:00Z', last_updated: '2026-12-17T08:00:00Z', paused: true, queued: false },
];

const context = vm.createContext({
    window: {},
    document,
    Headers,
    setInterval() {},
    setTimeout(callback) { callback(); },
    async fetch(path) {
        const responses = {
            '/api/health': { service: 'fixture', status: 'ok' },
            '/api/settings': { slots: [] },
            '/api/bin': [],
            '/api/tasks': board,
        };
        assert.ok(Object.hasOwn(responses, path), `unexpected request: ${path}`);
        return { ok: true, json: async () => responses[path] };
    },
});

const run = source => vm.runInContext(source, context, { timeout: 1000 });
const settle = () => new Promise(resolve => setImmediate(resolve));
const lane = name => element(`lane-${name}`).innerHTML;
const laneCodes = name => [...lane(name).matchAll(/id="task-card-(T\d+)"/g)].map(m => m[1]);
const cardClass = (name, code) => {
    const m = lane(name).match(new RegExp(`class="([^"]+)"\\s+id="task-card-${code}"`));
    assert.ok(m, `found card ${code} in lane-${name}`);
    return m[1].split(/\s+/);
};

async function verify() {
    run(script);
    await settle();
    await settle();

    // 1. Descending last_updated order in every lane, with stable tie-breaking and missing timestamps last.
    assert.deepEqual(laneCodes('todo'), ['T1', 'T2', 'T3', 'T4', 'T5']);
    assert.deepEqual(laneCodes('progress'), ['T8', 'T7']);
    assert.deepEqual(laneCodes('blocked'), ['T6']);
    assert.deepEqual(laneCodes('completed'), ['T11', 'T10', 'T9']);

    // 2. State styling classes:
    //    - Queued cards -> queued-card (beige)
    assert.ok(cardClass('todo', 'T4').includes('queued-card'));
    assert.ok(cardClass('todo', 'T5').includes('queued-card'));
    assert.ok(!cardClass('todo', 'T1').includes('queued-card'));
    assert.ok(!cardClass('todo', 'T1').includes('in-progress-card'));

    //    - Active slot-assigned card -> in-progress-card (light blue)
    assert.ok(cardClass('progress', 'T7').includes('in-progress-card'));
    //    - Paused / idle card in IN_PROGRESS -> neutral default (NOT in-progress-card!)
    assert.ok(!cardClass('progress', 'T8').includes('in-progress-card'));
    assert.ok(!cardClass('blocked', 'T6').includes('in-progress-card'));

    //    - Completed cards -> completed-card (green)
    assert.ok(cardClass('completed', 'T10').includes('completed-card'));
    assert.ok(cardClass('completed', 'T9').includes('completed-card'));
    assert.ok(!lane('completed').includes('⏸ Paused'), 'completed tasks must not show Paused badge');

    // 3. Retry button on failed card T6 carries btn-card-retry class.
    const blockedHtml = lane('blocked');
    assert.match(blockedHtml, /class="btn-card-action btn-card-retry"[^>]*data-card-action="retry"[^>]*data-task-code="T6"[^>]*>↺ Retry</);
}

verify().catch(err => {
    console.error(err);
    process.exit(1);
});
