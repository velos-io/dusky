const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const html = fs.readFileSync('board.html', 'utf8');
const script = html.match(/<script>([\s\S]*?)<\/script>/)?.[1];
assert.ok(script, 'served board includes its script');
assert.match(html, /<label\b[^>]*for="board-priority-filter"[^>]*>\s*Priority\s*<\/label>/);
const select = html.match(/<select\b[^>]*id="board-priority-filter"[^>]*>[\s\S]*?<\/select>/)?.[0];
assert.ok(select);
const lanes = html.match(/<div\b[^>]*class="swimlane-container"[^>]*>/)?.[0];
assert.ok(lanes);
assert.ok(html.indexOf(select) < html.indexOf(lanes));
const change = select.match(/onchange="([^"]+)"/)?.[1];
assert.ok(change);
const options = [...select.matchAll(/<option\b[^>]*value="([^"]*)"[^>]*>\s*([^<]+?)\s*<\/option>/g)]
    .map(([, value, label]) => [value, label]);
assert.deepEqual(options, [['', 'All priorities'], ['HIGH', 'High'], ['MEDIUM', 'Medium'], ['LOW', 'Low']]);
assert.match(html, /<div\b[^>]*id="created-task-notice"[^>]*\bhidden\b/);
assert.match(html, /<button\b[^>]*id="reveal-created-task"[^>]*type="button"[^>]*>Reveal task<\/button>/);

const elements = new Map();
let scrolledCard;
function element(id) {
    if (!elements.has(id)) {
        elements.set(id, {
            innerHTML: '',
            textContent: '',
            style: {},
            value: '',
            focus() { document.activeElement = this; },
            closest() { return null; },
            reset() {},
            classList: { add() {}, remove() {}, contains() { return false; } },
        });
    }
    return elements.get(id);
}

const document = {
    activeElement: null,
    getElementById(id) {
        if (!id.startsWith('task-card-')) return element(id);
        const visible = ['todo', 'progress', 'review', 'completed', 'blocked']
            .some(name => lane(name).includes(`id="${id}"`));
        return visible ? {
            style: {},
            scrollIntoView() { scrolledCard = id; },
            querySelector() { return element(`${id}-first-control`); },
        } : null;
    },
    addEventListener() {},
    documentElement: { removeAttribute() {} },
};
const filter = element('board-priority-filter');
filter.value = options[0][0];
const task = (code, priority, stage = 'PENDING', extra = {}) => ({
    code,
    priority,
    stage,
    status: stage === 'PENDING' ? 'BACKLOG' : stage,
    slug: code.toLowerCase(),
    paused: true,
    ...extra,
});
let board = [
    task('T1', '  mEdIuM  ', 'PENDING', { blocked_by: ['T3'] }),
    task('T2', ' high ', 'IN_PROGRESS'),
    task('T3', 'LOW', 'TASK_COMPLETED', { archived: true, status: 'CLOSED' }),
    task('T4', 'low', 'REVIEW_DONE'),
    task('T5', '<odd>'),
    task('T6', ''),
];
const requests = [];
let createResponse;
let deferredTaskRead;
const context = vm.createContext({
    window: {},
    document,
    Headers,
    setInterval() {},
    setTimeout(callback) { callback(); },
    async fetch(path, options) {
        const method = options?.method || 'GET';
        requests.push([path, method]);
        if (path === '/api/tasks' && method === 'POST') {
            assert.ok(createResponse, 'unexpected create request');
            const response = createResponse;
            createResponse = undefined;
            assert.equal(JSON.parse(options.body).priority, response.priority);
            return { ok: !response.error, json: async () => response };
        }
        assert.equal(method, 'GET', 'filtering and refresh are read-only');
        if (path === '/api/tasks' && deferredTaskRead) {
            const response = deferredTaskRead;
            deferredTaskRead = undefined;
            await response;
        }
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
function choose(value) {
    const before = requests.length;
    filter.value = value;
    run(change);
    assert.equal(requests.length, before, 'filter changes use the cached task snapshot');
}

async function verify() {
    run(script);
    await settle();
    checkLane('todo', ['T1', 'T5', 'T6']);
    checkLane('progress', ['T2']);
    checkLane('review', ['T4']);
    checkLane('completed', []);
    checkLane('blocked', []);
    assert.match(lane('todo'), /priority-MEDIUM">MEDIUM/);
    assert.match(lane('todo'), /&lt;ODD&gt;/);

    filter.focus();
    choose('MEDIUM');
    checkLane('todo', ['T1']);
    assert.match(lane('todo'), /startTask\('T1'\)/);
    assert.match(lane('todo'), /Prerequisite T3 satisfied/);
    checkLane('review', []);
    assert.match(lane('review'), /No tasks match this priority/);
    assert.match(lane('blocked'), /No tasks in blocked/);

    board = [...board, task('T7', 'medium', 'REVIEW_DONE')];
    const beforeRefresh = requests.filter(([path]) => path === '/api/tasks').length;
    run('refreshBoard()');
    await settle();
    assert.equal(requests.filter(([path]) => path === '/api/tasks').length, beforeRefresh + 1);
    assert.equal(filter.value, 'MEDIUM');
    assert.equal(document.activeElement, filter);
    checkLane('review', ['T7']);

    choose('HIGH');
    checkLane('todo', ['T6']);
    checkLane('progress', ['T2']);

    choose('LOW');
    checkLane('todo', []);
    assert.match(lane('todo'), /No tasks match this priority/);
    checkLane('review', ['T4']);
    checkLane('completed', []);
    run('toggleShowArchived(true)');
    await settle();
    checkLane('completed', ['T3']);
    checkLane('review', ['T4']);

    choose('');
    checkLane('todo', ['T1', 'T5', 'T6']);
    checkLane('progress', ['T2']);
    checkLane('review', ['T4', 'T7']);
    checkLane('completed', ['T3']);
    assert.ok(requests.every(([, method]) => method === 'GET'), 'all recorded requests are read-only');
}

async function create(response) {
    createResponse = response;
    element('task-slug').value = response.slug || 'failed-draft';
    element('task-priority').value = response.priority;
    run('handleCreateTask({ preventDefault() {} })');
    await settle();
    assert.equal(createResponse, undefined);
}

async function verifyCreateReveal() {
    const notice = element('created-task-notice');
    const button = element('reveal-created-task');
    const hiddenTask = task('T8', 'LOW', 'TASK_CREATED');
    choose('HIGH');
    board = [...board, hiddenTask];
    await create(hiddenTask);
    assert.equal(filter.value, 'HIGH');
    assert.equal(notice.hidden, false);
    assert.match(element('created-task-message').textContent, /T8 is hidden by the selected priority/);
    assert.equal(document.getElementById('task-card-T8'), null);
    run('refreshBoard()');
    await settle();
    assert.equal(notice.hidden, false);
    assert.equal(filter.value, 'HIGH');

    button.focus();
    const beforeReveal = requests.length;
    await button.onclick();
    assert.equal(requests.length, beforeReveal, 'revealing a cached task uses the snapshot');
    assert.equal(filter.value, '');
    assert.equal(notice.hidden, true);
    assert.equal(scrolledCard, 'task-card-T8');
    assert.equal(document.activeElement, element('task-card-T8-first-control'));
    assert.match(lane('todo'), /startTask\('T8'\)/);

    choose('HIGH');
    const matchingTask = task('T9', 'HIGH', 'TASK_CREATED');
    board = [...board, matchingTask];
    await create(matchingTask);
    assert.equal(filter.value, 'HIGH');
    assert.equal(notice.hidden, true);
    assert.match(element('toast').textContent, /Created task T9/);
    assert.ok(document.getElementById('task-card-T9'));

    const delayedTask = task('T10', 'LOW', 'TASK_CREATED');
    await create(delayedTask);
    assert.equal(notice.hidden, false);
    let finishRead;
    deferredTaskRead = new Promise(resolve => { finishRead = resolve; });
    button.focus();
    const beforeRead = requests.length;
    const reveal = button.onclick();
    assert.deepEqual(requests.slice(beforeRead), [['/api/tasks', 'GET']]);
    board = [...board, delayedTask];
    filter.focus();
    finishRead();
    await reveal;
    assert.ok(document.getElementById('task-card-T10'));
    assert.equal(document.activeElement, filter, 'late reads respect later focus');
    assert.equal(notice.hidden, true);

    choose('HIGH');
    await create({ priority: 'LOW', error: 'Fixture rejected draft' });
    assert.equal(filter.value, 'HIGH');
    assert.equal(notice.hidden, true);
    assert.equal(button.onclick, null);
    assert.equal(element('toast').textContent, 'Failed to create task: Fixture rejected draft');
    assert.deepEqual(requests.filter(([, method]) => method !== 'GET'), Array(4).fill(['/api/tasks', 'POST']));
}

verify().then(verifyCreateReveal).catch(error => {
    console.error(error);
    process.exitCode = 1;
});
