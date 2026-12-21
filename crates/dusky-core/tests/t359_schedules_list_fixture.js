'use strict';

const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const vm = require('node:vm');

const script = readFileSync('board.html', 'utf8').match(/<script>([\s\S]*?)<\/script>/)?.[1];
assert.ok(script, 'served board contains its script');
assert.ok(
    !script.includes('formatLocalDateTime'),
    'schedules list must not reference undefined formatLocalDateTime helper',
);

const elements = new Map();
function element(id) {
    if (!elements.has(id)) {
        elements.set(id, {
            innerHTML: '',
            textContent: '',
            classList: {
                _set: new Set(),
                add(c) { this._set.add(c); },
                remove(c) { this._set.delete(c); },
                contains(c) { return this._set.has(c); },
            },
        });
    }
    return elements.get(id);
}

const schedules = [
    {
        id: 'sched-1',
        title: 'Nightly tests',
        description: 'Improve coverage',
        enabled: true,
        schedule: { kind: 'daily', time_of_day: '09:00' },
        next_run_at: '2026-12-25T09:00:00Z',
        last_run_at: '2026-12-24T09:00:00Z',
        last_task_code: 'T12',
        run_count: 7,
        auto_start: true,
        skip_if_active: true,
        repo_ids: [],
    },
];

const context = vm.createContext({
    window: {},
    document: {
        getElementById: element,
        addEventListener() {},
        documentElement: { removeAttribute() {}, setAttribute() {} },
        querySelectorAll() { return []; },
        querySelector() { return null; },
        createElement() {
            return {
                innerHTML: '',
                style: {},
                classList: { add() {}, remove() {} },
                appendChild() {},
                addEventListener() {},
            };
        },
    },
    Headers: Map,
    EventSource: class {
        addEventListener() {}
        close() {}
    },
    setInterval() {},
    setTimeout(callback) {
        callback();
    },
    async fetch(path) {
        if (path === '/api/health') {
            return { ok: true, json: async () => ({ service: 'fixture', status: 'ok' }) };
        }
        if (path === '/api/settings') {
            return {
                ok: true,
                json: async () => ({ slots: [], parallelism: 1, provider: 'claude', available_providers: [] }),
            };
        }
        if (path === '/api/bin') return { ok: true, json: async () => [] };
        if (path === '/api/tasks') return { ok: true, json: async () => [] };
        if (path === '/api/schedules') return { ok: true, json: async () => schedules };
        throw new Error(`unexpected fetch: ${path}`);
    },
});

vm.runInContext(script, context, { timeout: 2000 });

const settle = () => new Promise((resolve) => setImmediate(resolve));

async function verify() {
    await settle();
    await settle();

    context.window.registeredSchedules = schedules;
    context.window.registeredRepositories = [];
    vm.runInContext('renderSchedulesList()', context, { timeout: 1000 });

    const html = element('schedules-list-container').innerHTML;
    assert.ok(html.includes('Nightly tests'), 'schedule title rendered');
    assert.ok(html.includes('Runs: 7'), 'run_count rendered');
    assert.ok(html.includes('T12'), 'last_task_code rendered');
    assert.ok(html.includes('schedule-item'), 'schedule card markup present');
    assert.ok(html.includes('Next:'), 'next run label present');
    assert.ok(html.includes('Last:'), 'last run label present');
    assert.ok(!html.includes('Loading schedules'), 'list must not be stuck loading');
}

verify().catch((err) => {
    console.error(err);
    process.exit(1);
});