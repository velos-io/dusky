'use strict';

const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const vm = require('node:vm');

const script = readFileSync('board.html', 'utf8').match(/<script>([\s\S]*?)<\/script>/)?.[1];
assert.ok(script, 'served board contains its script');
const initialTime = 1_800_000_000;
const ageField = 'slot_acquired_at_unix_secs';
const task = (code, extra = {}) => ({
    code,
    slug: code.toLowerCase(),
    priority: 'HIGH',
    stage: 'IN_PROGRESS',
    status: 'IMPLEMENT_IN_PROGRESS',
    paused: false,
    pid: 100 + Number(code.slice(1)),
    ...extra,
});
const waiting = task('T1', { userInput: 'REQUIRED', [ageField]: initialTime - 20 });
const running = task('T2', { [ageField]: initialTime - 80 });
const queued = task('T3', { queued: true, queue_position: 1, pid: null, [ageField]: initialTime - 120 });
const missing = task('T4');
const malformed = task('T5', { [ageField]: 'not a timestamp' });
const ahead = task('T6', { [ageField]: initialTime + 60 });
const numericString = task('T7', { [ageField]: String(initialTime - 1) });
const completed = task('T8', { stage: 'TASK_COMPLETED', status: 'CLOSED' });
const settle = () => new Promise(resolve => setImmediate(resolve));

function openBoard(rows, unixSeconds) {
    const elements = new Map();
    function element(id) {
        if (!elements.has(id)) {
            elements.set(id, {
                innerHTML: '', textContent: '', value: '',
                classList: { contains() { return false; } },
            });
        }
        return elements.get(id);
    }
    class FixtureDate extends Date {
        static now() { return unixSeconds * 1000; }
    }
    let poll;
    const requests = [];
    const unexpected = [];
    const context = vm.createContext({
        document: {
            activeElement: null,
            getElementById: element,
            addEventListener() {},
            documentElement: { removeAttribute() {} },
        },
        window: {},
        Date: FixtureDate,
        Headers: Map,
        setInterval(callback, delay) {
            assert.equal(delay, 5000, 'existing board polling cadence');
            poll = callback;
        },
        async fetch(path, options) {
            const method = options?.method || 'GET';
            requests.push([path, method]);
            const responses = {
                '/api/health': { service: 'fixture', status: 'ok' },
                '/api/settings': { slots: [], parallelism: 1, active_slots: 0 },
                '/api/bin': [],
                '/api/tasks': rows,
            };
            if (method !== 'GET' || !Object.hasOwn(responses, path)) {
                unexpected.push([path, method]);
                throw new Error('Unexpected fixture request');
            }
            return { ok: true, json: async () => responses[path] };
        },
    });
    vm.runInContext(script, context, { timeout: 1000 });
    assert.equal(typeof poll, 'function', 'the shipped script schedules its refresh');

    return {
        async refresh(nextRows, now) {
            rows = nextRows;
            unixSeconds = now;
            const before = requests.length;
            poll();
            await settle();
            assert.deepEqual(requests.slice(before).sort(), [
                ['/api/bin', 'GET'], ['/api/health', 'GET'], ['/api/settings', 'GET'], ['/api/tasks', 'GET']
            ], 'one normal board poll without per-card requests');
        },
        card(lane, code) {
            const html = element('lane-' + lane).innerHTML;
            const start = html.indexOf('id="task-card-' + code + '"');
            assert.ok(start >= 0, 'card ' + code + ' is in ' + lane);
            const end = html.indexOf('id="task-card-', start + 1);
            return html.slice(start, end < 0 ? undefined : end);
        },
        assertReadOnly() {
            assert.deepEqual(unexpected, []);
        },
    };
}

function assertAge(board, lane, code, expected) {
    const card = board.card(lane, code);
    const badges = [...card.matchAll(/<span\b[^>]*\btask-slot-age\b[^>]*>([^<]*)<\/span>/g)];
    assert.deepEqual(badges.map(([, text]) => text.trim()),
        expected === undefined ? [] : ['Slot age: ' + expected], code + ' slot age');
}

async function verify() {
    const rows = [waiting, running, queued, missing, malformed, ahead, numericString, completed];
    const board = openBoard(rows, initialTime);
    await settle();
    assertAge(board, 'progress', 'T1', '20s');
    assertAge(board, 'progress', 'T2', '1m 20s');
    assertAge(board, 'todo', 'T3');
    for (const code of ['T4', 'T5', 'T6', 'T7']) {
        assertAge(board, 'progress', code);
        assert.match(board.card('progress', code), /openLogInspector\('/, 'Inspect survives missing age');
    }
    assertAge(board, 'completed', 'T8');
    assert.match(board.card('progress', 'T1'), /promptTaskAnswer\('T1'\)/);
    assert.match(board.card('progress', 'T2'), /pauseTask\('T2', 'graceful'\)/);
    assert.match(board.card('todo', 'T3'), /Cancel queue/);

    await board.refresh(rows, initialTime + 39);
    assertAge(board, 'progress', 'T1', '59s');
    assertAge(board, 'progress', 'T2', '1m 59s');
    await board.refresh(rows, initialTime + 41);
    assertAge(board, 'progress', 'T1', '1m 1s');
    assertAge(board, 'progress', 'T2', '2m 1s');

    const reopened = openBoard([waiting, running], initialTime + 3640);
    await settle();
    assertAge(reopened, 'progress', 'T1', '1h 1m');
    assertAge(reopened, 'progress', 'T2', '1h 2m');

    const released = task('T2', { paused: true, pid: null });
    await board.refresh([waiting, released], initialTime + 42);
    assertAge(board, 'progress', 'T2');
    assert.match(board.card('progress', 'T2'), /startTask\('T2'\)/);

    const reacquired = { ...running, [ageField]: initialTime + 42 };
    await board.refresh([waiting, reacquired], initialTime + 46);
    assertAge(board, 'progress', 'T2', '4s');
    assert.match(board.card('progress', 'T2'), /PID: 102/);
    board.assertReadOnly();
    reopened.assertReadOnly();
}

verify().catch(error => {
    console.error(error);
    process.exitCode = 1;
});
