'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const html = fs.readFileSync('board.html', 'utf8');
const script = html.match(/<script>([\s\S]*?)<\/script>/)?.[1];
assert.ok(script, 'served board includes its script');
assert.match(html, /<label\b[^>]*for="board-status-filter"[^>]*>\s*Workflow status\s*<\/label>/);
const statusSelectHtml = html.match(/<select\b[^>]*id="board-status-filter"[^>]*>[\s\S]*?<\/select>/)?.[0];
assert.ok(statusSelectHtml, 'served board includes workflow status select');
const lanesHtml = html.match(/<div\b[^>]*class="swimlane-container"[^>]*>/)?.[0];
assert.ok(lanesHtml && html.indexOf(statusSelectHtml) < html.indexOf(lanesHtml));
assert.match(statusSelectHtml, /<option\b[^>]*value=""[^>]*>\s*All statuses\s*<\/option>/);
const statusChange = statusSelectHtml.match(/onchange="([^"]+)"/)?.[1];
assert.ok(statusChange, 'status select has onchange handler');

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
    documentElement: { removeAttribute() {} },
};

const priorityFilter = element('board-priority-filter');
const statusFilter = element('board-status-filter');

let board = [
    { code: 'T1', slug: 'high-verify-fail', priority: 'HIGH', stage: 'IN_PROGRESS', status: '  verify_fail ', paused: true },
    { code: 'T2', slug: 'low-verify-fail', priority: 'LOW', stage: 'IN_PROGRESS', status: 'VERIFY_FAIL', paused: true },
    { code: 'T3', slug: 'high-failed', priority: 'HIGH', stage: 'FAILED', status: 'FAILED', paused: true },
    { code: 'T4', slug: 'no-status-fallback', priority: 'MEDIUM', stage: 'PENDING', paused: true },
    { code: 'T5', slug: 'stage-differs-status', priority: 'HIGH', stage: 'IN_PROGRESS', status: 'IMPLEMENT_DONE', paused: true, blocked_by: ['T6'] },
    { code: 'T6', slug: 'archived-done', priority: 'LOW', stage: 'TASK_COMPLETED', status: 'CLOSED', archived: true, paused: false },
    { code: 'T7', slug: 'queued-backlog', priority: 'HIGH', stage: 'PENDING', status: 'BACKLOG', queued: true, queue_position: 1, paused: true },
    { code: 'T8', slug: 'hostile-status', priority: 'LOW', stage: 'PENDING', status: '<img src=x>', paused: true },
];

const requests = [];
const context = vm.createContext({
    window: {},
    document,
    Headers,
    setInterval() {},
    setTimeout(callback) { callback(); },
    async fetch(path, options) {
        const method = options?.method || 'GET';
        requests.push([path, method]);
        assert.equal(method, 'GET', 'all requests must be read-only GETs');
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

function checkLane(name, codes) {
    assert.equal(Number(element(`count-${name}`).textContent), codes.length, `${name} count`);
    assert.deepEqual([...lane(name).matchAll(/id="task-card-(T\d+)"/g)].map(match => match[1]), codes);
}

function chooseStatus(value) {
    const before = requests.length;
    statusFilter.value = value;
    run(statusChange);
    assert.equal(requests.length, before, 'status filter change uses cached snapshot');
}

function choosePriority(value) {
    const before = requests.length;
    priorityFilter.value = value;
    run('renderTasks(window.lastLoadedTasks || [])');
    assert.equal(requests.length, before, 'priority filter change uses cached snapshot');
}

async function verify() {
    run(script);
    await settle();

    // Baseline: all statuses shown; archived T6 remains hidden; dynamic options populated and escaped.
    assert.equal(statusFilter.value, '');
    assert.match(statusFilter.innerHTML, /<option value="VERIFY_FAIL">VERIFY FAIL<\/option>/);
    assert.match(statusFilter.innerHTML, /<option value="TASK_CREATED">TASK CREATED<\/option>/);
    assert.match(statusFilter.innerHTML, /&lt;IMG SRC=X&gt;/);
    assert.doesNotMatch(statusFilter.innerHTML, /<img src=x>/i);
    checkLane('todo', ['T4', 'T7', 'T8']);
    checkLane('progress', ['T5']);
    checkLane('blocked', ['T1', 'T2', 'T3']);
    checkLane('review', []);
    checkLane('completed', []);

    // 1. Workflow status VERIFY_FAIL under All priorities isolates both HIGH T1 and LOW T2, excluding FAILED T3.
    chooseStatus('VERIFY_FAIL');
    checkLane('blocked', ['T1', 'T2']);
    checkLane('todo', []);
    checkLane('progress', []);
    checkLane('review', []);
    assert.match(lane('todo'), /No tasks match this workflow status/);
    assert.match(lane('review'), /No tasks in review/);

    // 2. Intersect VERIFY_FAIL + LOW -> only T2 visible.
    choosePriority('LOW');
    checkLane('blocked', ['T2']);
    assert.match(lane('todo'), /No tasks match the selected filters/);

    // 3. Clearing workflow status restores all LOW cards while keeping LOW priority filter selected.
    chooseStatus('');
    assert.equal(priorityFilter.value, 'LOW');
    checkLane('blocked', ['T2']);
    checkLane('todo', ['T8']);
    checkLane('completed', []); // Archived T6 still hidden by archive setting!

    // 4. Absent-status fallback (TASK_CREATED) and stage-vs-status distinction (IMPLEMENT_DONE).
    choosePriority('');
    chooseStatus('TASK_CREATED');
    checkLane('todo', ['T4']);
    checkLane('progress', []);

    chooseStatus('IMPLEMENT_DONE');
    checkLane('progress', ['T5']);
    assert.match(lane('progress'), /Prerequisite T6 satisfied/, 'prerequisites still evaluate against full snapshot');

    // 5. Composition of workflow status and priority filters (T270 queued checkbox retired in T282).
    choosePriority('HIGH');
    chooseStatus('BACKLOG');
    checkLane('todo', ['T7']);
    chooseStatus('TASK_CREATED');
    checkLane('todo', []);
    assert.match(lane('todo'), /No tasks match the selected filters/);
    choosePriority('');

    // 6. Polling retains selected status across transition and when the final match disappears.
    chooseStatus('VERIFY_FAIL');
    checkLane('blocked', ['T1', 'T2']);

    // T1 transitions from VERIFY_FAIL -> VERIFY_DONE; T2 remains.
    board = board.map(t => t.code === 'T1' ? { ...t, status: 'VERIFY_DONE' } : t);
    run('refreshBoard()');
    await settle();
    assert.equal(statusFilter.value, 'VERIFY_FAIL');
    checkLane('blocked', ['T2']);

    // Last matching VERIFY_FAIL task (T2) transitions away -> selection stays intact with intelligible empty state.
    board = board.map(t => t.code === 'T2' ? { ...t, status: 'VERIFY_DONE' } : t);
    run('refreshBoard()');
    await settle();
    assert.equal(statusFilter.value, 'VERIFY_FAIL');
    assert.match(statusFilter.innerHTML, /<option value="VERIFY_FAIL">VERIFY FAIL<\/option>/);
    checkLane('blocked', []);
    assert.match(lane('blocked'), /No tasks match this workflow status/);
    assert.match(lane('review'), /No tasks in review/);

    // 7. Clearing restores full board; archive setting remains respected.
    chooseStatus('');
    checkLane('blocked', ['T3']);
    checkLane('progress', ['T1', 'T2', 'T5']);
    checkLane('completed', []);
    assert.ok(requests.every(([, method]) => method === 'GET'), 'no mutations performed');
}

verify().catch(error => {
    console.error(error);
    process.exitCode = 1;
});
