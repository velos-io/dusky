'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const html = fs.readFileSync('board.html', 'utf8');
const script = html.match(/<script>([\s\S]*?)<\/script>/)?.[1];
assert.ok(script, 'served board includes its script');
assert.ok(html.includes('id="inspector-started-at"'), 'inspector header includes started_at badge');

const elements = new Map();
function element(id) {
    if (!elements.has(id)) {
        elements.set(id, {
            innerHTML: '',
            textContent: '',
            title: '',
            style: {},
            value: '',
            checked: false,
            disabled: false,
            focus() { document.activeElement = this; },
            closest() { return null; },
            setAttribute() {},
            replaceChildren() { this.innerHTML = ''; },
            appendChild() {},
            querySelectorAll() { return []; },
            querySelector() { return null; },
            addEventListener() {},
            classList: {
                _set: new Set(),
                add(c) { this._set.add(c); },
                remove(c) { this._set.delete(c); },
                contains(c) { return this._set.has(c); },
                toggle(c) {
                    if (this._set.has(c)) { this._set.delete(c); return false; }
                    this._set.add(c); return true;
                },
            },
        });
    }
    return elements.get(id);
}

const document = {
    activeElement: null,
    getElementById: element,
    querySelectorAll() { return []; },
    querySelector() { return null; },
    createElement(tag) {
        return {
            tagName: tag,
            className: '',
            innerHTML: '',
            textContent: '',
            style: {},
            dataset: {},
            setAttribute() {},
            appendChild() {},
            addEventListener() {},
            classList: { add() {}, remove() {}, contains() { return false; } },
        };
    },
    addEventListener() {},
    documentElement: { removeAttribute() {}, setAttribute() {} },
};

const board = [
    {
        code: 'T1',
        slug: 'unstarted-task-started',
        title: 'Metadata started without slot',
        priority: 'HIGH',
        stage: 'TASK_STARTED',
        status: 'TASK_STARTED',
        created: '2026-12-10T01:00:00Z',
        last_updated: '2026-12-10T02:00:00Z',
        paused: true,
        queued: false,
    },
    {
        code: 'T2',
        slug: 'slot-assigned-task',
        title: 'Slot assigned task',
        priority: 'HIGH',
        stage: 'IN_PROGRESS',
        status: 'IMPLEMENT_IN_PROGRESS',
        created: '2026-12-10T01:00:00Z',
        started_at: '2026-12-14T09:30:00Z',
        last_updated: '2026-12-14T09:35:00Z',
        paused: false,
        pid: 4321,
        queued: false,
    },
    {
        code: 'T3',
        slug: 'hostile-started',
        title: 'Hostile started timestamp',
        priority: 'HIGH',
        stage: 'PENDING',
        status: 'BACKLOG',
        created: '2026-12-10T01:00:00Z',
        started_at: '<img src=x onerror="window.__xss=1">2026-12-15',
        last_updated: '2026-12-15T01:00:00Z',
        paused: true,
        queued: false,
    },
];

const context = vm.createContext({
    window: {},
    document,
    Headers,
    EventSource: class FakeEventSource {
        addEventListener() {}
        close() {}
    },
    setInterval() {},
    setTimeout(callback) { callback(); },
    async fetch(path) {
        if (path === '/api/health') return { ok: true, json: async () => ({ service: 'fixture', status: 'ok' }) };
        if (path === '/api/settings') return { ok: true, json: async () => ({ slots: [], parallelism: 1, provider: 'claude', available_providers: [] }) };
        if (path === '/api/bin') return { ok: true, json: async () => [] };
        if (path === '/api/tasks') return { ok: true, json: async () => board };
        if (path.endsWith('/artifacts')) return { ok: true, json: async () => ({ artifacts: [{ path: 'status.log', content: 'task:\n  status: complete\nrequirement:\n  status: pending\n' }] }) };
        if (path.endsWith('/logs')) return { ok: true, json: async () => ({ logs: [] }) };
        if (path.endsWith('/analytics')) return { ok: true, json: async () => ({ total_runs: 0, total_duration_ms: 0, phase_count: 0, latest_status: 'idle' }) };
        throw new Error(`unexpected fetch: ${path}`);
    },
});

const run = source => vm.runInContext(source, context, { timeout: 1000 });
const settle = () => new Promise(resolve => setImmediate(resolve));

async function verify() {
    run(script);
    await settle();
    await settle();

    // 1. T1 (TASK_STARTED without started_at) renders creation date in .card-time and "Not started" in .card-start-time.
    const progressHtml = element('lane-progress').innerHTML;
    function cardSlice(laneHtml, code) {
        const start = laneHtml.indexOf(`id="task-card-${code}"`);
        assert.ok(start >= 0, `${code} card rendered in lane`);
        const next = laneHtml.indexOf('id="task-card-', start + 1);
        return next >= 0 ? laneHtml.slice(start, next) : laneHtml.slice(start);
    }
    const t1Card = cardSlice(progressHtml, 'T1');
    assert.match(t1Card, /class="card-time"[^>]*>2026-12-10</);
    assert.match(t1Card, /class="card-start-time card-start-unstarted"[^>]*>Not started</);

    // 2. T2 (slot assigned on 2026-12-14) renders creation date AND "Started: 2026-12-14" with full ISO tooltip.
    const t2Card = cardSlice(progressHtml, 'T2');
    assert.match(t2Card, /class="card-time"[^>]*>2026-12-10</);
    assert.match(t2Card, /title="Started \(slot assigned\): 2026-12-14T09:30:00Z"[^>]*>Started: 2026-12-14</);

    // 3. T3 hostile started_at is HTML-escaped with zero raw <img tags.
    const todoHtml = element('lane-todo').innerHTML;
    assert.ok(!todoHtml.includes('<img'), 'hostile started_at must be HTML-escaped');
    assert.ok(todoHtml.includes('&lt;img src=x'), 'escaped literal text must be rendered');

    // 4. Inspector for T1 shows "Not started" and does NOT fall back to created date in Pipeline Steps.
    run("openLogInspector('T1')");
    await settle();
    await settle();
    assert.equal(element('inspector-started-at').textContent, 'Not started');
    const t1StepsHtml = element('inspector-steps-table-container').innerHTML;
    assert.ok(!t1StepsHtml.includes('2026-12-10'), 'unstarted task inspector table must not show creation date as step start');

    // 5. Inspector for T2 shows "Started: ..." based on slot-assigned started_at, not creation date.
    run("openLogInspector('T2')");
    await settle();
    await settle();
    assert.match(element('inspector-started-at').textContent, /^Started: /);
    assert.equal(element('inspector-started-at').title, 'Started (slot assigned): 2026-12-14T09:30:00Z');
    const t2StepsHtml = element('inspector-steps-table-container').innerHTML;
    assert.ok(!t2StepsHtml.includes('2026-12-10'), 'started task inspector table must not show creation date as step start');
}

verify().catch(err => {
    console.error(err);
    process.exit(1);
});
